use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use regex::Regex;
use sentry::Envelope;
use serde::Serialize;
use tauri::State;

use crate::logs::PendingLogs;
use crate::outbox::drain::{Drainer, DropReason, EntryFate};
use crate::outbox::sender::HttpSender;
use crate::outbox::{blocking, Outbox};
use crate::{client, contact_email, outbox, Config};

pub(crate) type Sentry<'a> = State<'a, Arc<SentryState>>;

/// What became of a report the user pressed Send on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SendOutcome {
    /// Sentry has it.
    Sent,
    /// Kept on disk; it goes out when a connection returns.
    Queued,
}

/// `Sent` only ever means Sentry has this report; anything else it could have
/// become is either still waiting or an outright failure.
pub(crate) fn outcome(fate: EntryFate) -> anyhow::Result<SendOutcome> {
    match fate {
        EntryFate::Delivered => Ok(SendOutcome::Sent),
        EntryFate::Waiting => Ok(SendOutcome::Queued),
        EntryFate::Dropped(why) => Err(anyhow::anyhow!("{}", explain(why))),
    }
}

/// What to tell the user, and Sentry, about a report that went nowhere.
fn explain(why: DropReason) -> String {
    match why {
        DropReason::Refused {
            status: Some(status),
        } => {
            format!("Sentry refused the report: {status}")
        }
        DropReason::Refused { status: None } => {
            "the report could not be turned into a request".to_owned()
        }
        DropReason::Unreadable => "the queued report could not be read back".to_owned(),
        DropReason::Vanished => {
            "the queued report was discarded before it could be sent".to_owned()
        }
    }
}

/// What a `SentryState` over `data_dir` keeps on disk. One step failing does
/// not spare the next: what is left would be sent on the next launch.
pub(crate) fn erase_files(data_dir: &Path) -> std::io::Result<()> {
    let email_forgotten = contact_email::save(data_dir, None);
    let outbox_emptied = outbox::erase(data_dir);
    email_forgotten.and(outbox_emptied)
}

pub struct SentryState {
    /// A guard rather than a `Client` so the SDK stays initialized for this
    /// state's lifetime. Derefs to the client.
    pub(crate) client: sentry::ClientInitGuard,
    pub(crate) redact: Vec<Regex>,
    pub(crate) logs_dir: PathBuf,
    pub(crate) extra_logs_dirs: Vec<crate::NamedLogDir>,
    pub(crate) data_dir: PathBuf,
    pub(crate) contact_email: RwLock<Option<String>>,
    pub(crate) pending: Arc<PendingLogs>,
    pub(crate) outbox: Arc<Outbox>,
    pub(crate) drainer: Arc<Drainer<HttpSender>>,
}

impl SentryState {
    pub(crate) fn new(config: Config) -> Arc<Self> {
        let pending = Arc::new(PendingLogs::default());
        let outbox = Arc::new(Outbox::new(&config.data_dir));
        let drainer = Drainer::spawn(
            outbox.clone(),
            Arc::new(HttpSender::new(config.dsn.clone())),
        );
        Arc::new(Self {
            client: sentry::init(client::options(&config, pending.clone())),
            redact: config.redact,
            logs_dir: config.logs_dir,
            extra_logs_dirs: config.extra_logs_dirs,
            contact_email: RwLock::new(contact_email::load(&config.data_dir)),
            data_dir: config.data_dir,
            pending,
            outbox,
            drainer,
        })
    }

    /// The named log directories to attach to reports, with the main app log
    /// dir always first.
    pub(crate) fn log_attachment_dirs(&self) -> Vec<(&str, &Path)> {
        let mut logs: Vec<(&str, &Path)> = vec![("Dash Chat.log", &self.logs_dir)];
        logs.extend(
            self.extra_logs_dirs
                .iter()
                .map(|named| (named.name.as_str(), named.dir.as_path())),
        );
        logs
    }

    pub(crate) fn contact_email(&self) -> Option<String> {
        self.contact_email.read().ok()?.clone()
    }

    /// The email goes from memory first, so that a crash stored while the disk
    /// is being emptied cannot carry it.
    pub(crate) fn erase(&self) -> std::io::Result<()> {
        *self
            .contact_email
            .write()
            .unwrap_or_else(PoisonError::into_inner) = None;
        erase_files(&self.data_dir)
    }

    /// Queue a user-approved report and try to deliver it now. The answer is
    /// about this report, not about whatever else the drain found.
    pub(crate) async fn send(&self, envelope: Envelope) -> anyhow::Result<SendOutcome> {
        let outbox = self.outbox.clone();
        let queued = blocking(move || outbox.enqueue(&envelope)).await?;
        outcome(self.drainer.drain_watching(&queued).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::net::TcpListener;

    use sentry::protocol::Event;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use crate::testing::config;

    #[tokio::test]
    async fn a_report_that_cannot_go_out_now_waits_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        // Bound and dropped, so the port is one nothing answers on.
        let addr = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let mut config = config(dir.path());
        config.dsn = format!("http://key@{addr}/1").parse().unwrap();
        let state = SentryState::new(config);

        let outcome = state
            .send(
                Event {
                    message: Some("a report".into()),
                    ..Default::default()
                }
                .into(),
            )
            .await
            .unwrap();

        assert_eq!(outcome, SendOutcome::Queued);
        assert_eq!(state.outbox.queued().len(), 1);
    }

    fn files_under(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .flat_map(|path| match path.is_dir() {
                true => files_under(&path),
                false => vec![path],
            })
            .collect()
    }

    fn report(state: &SentryState) -> Envelope {
        let event = Event {
            message: Some("a report".into()),
            ..Default::default()
        };
        crate::envelope::build_envelope(state, event, vec![]).expect("before_send dropped it")
    }

    #[tokio::test]
    async fn erasing_forgets_every_report_and_the_contact_email_and_still_sends() {
        let dir = tempfile::tempdir().unwrap();
        // Bound and dropped, so the port is one nothing answers on.
        let addr = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let mut config = config(dir.path());
        config.dsn = format!("http://key@{addr}/1").parse().unwrap();
        contact_email::save(dir.path(), Some("me@example.org")).unwrap();
        let state = SentryState::new(config);
        let queued = report(&state);
        assert!(queued.event().unwrap().user.is_some());
        state.send(queued).await.unwrap();
        state.outbox.hold(&report(&state)).unwrap();

        state.erase().unwrap();

        assert_eq!(files_under(dir.path()), Vec::<PathBuf>::new());
        assert!(state.outbox.queued().is_empty());
        assert!(!state.outbox.has_held());
        assert_eq!(state.contact_email(), None);

        let after = report(&state);
        assert!(after.event().unwrap().user.is_none());
        assert_eq!(state.send(after).await.unwrap(), SendOutcome::Queued);
        assert_eq!(state.outbox.queued().len(), 1);
    }

    #[tokio::test]
    async fn what_an_earlier_build_kept_is_erased_without_a_plugin() {
        let dir = tempfile::tempdir().unwrap();
        // Bound and dropped, so the port is one nothing answers on.
        let addr = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let mut config = config(dir.path());
        config.dsn = format!("http://key@{addr}/1").parse().unwrap();
        contact_email::save(dir.path(), Some("me@example.org")).unwrap();
        let earlier_build = SentryState::new(config);
        earlier_build.send(report(&earlier_build)).await.unwrap();
        earlier_build.outbox.hold(&report(&earlier_build)).unwrap();
        assert_eq!(files_under(dir.path()).len(), 3);

        erase_files(dir.path()).unwrap();

        assert_eq!(files_under(dir.path()), Vec::<PathBuf>::new());
    }

    #[tokio::test]
    async fn a_report_sentry_refuses_is_never_reported_as_sent() {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut sink = [0u8; 4096];
            let read = stream.read(&mut sink).await.unwrap();
            assert!(read > 0, "no request arrived");
            stream
                .write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n")
                .await
                .ok();
        });
        let mut config = config(dir.path());
        config.dsn = format!("http://key@{addr}/1").parse().unwrap();
        let state = SentryState::new(config);

        let sent = state
            .send(
                Event {
                    message: Some("a refused report".into()),
                    ..Default::default()
                }
                .into(),
            )
            .await;

        assert!(sent.is_err(), "got: {sent:?}");
        assert!(state.outbox.queued().is_empty());
    }

    #[tokio::test]
    async fn a_report_too_big_to_keep_is_never_reported_as_sent() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config(dir.path());
        config.dsn = "http://key@127.0.0.1:1/1".parse().unwrap();
        let state = SentryState::new(config);

        let sent = state
            .send(
                Event {
                    message: Some("x".repeat(crate::outbox::retention::MAX_BYTES as usize + 1)),
                    ..Default::default()
                }
                .into(),
            )
            .await;

        assert!(sent.is_err(), "got: {sent:?}");
        assert!(state.outbox.queued().is_empty());
    }
}
