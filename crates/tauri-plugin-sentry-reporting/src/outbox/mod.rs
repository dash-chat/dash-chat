//! Reports waiting on disk for a connection.
//!
//! Everything here is already redacted: an entry only ever arrives as an
//! `Envelope`, and the only way to build one is through `envelope::build_envelope`
//! or `feedback::build_feedback`, both of which run `prepare_event` first.
//!
//! Nothing outside this module knows the on-disk layout or the retry policy.

pub(crate) mod drain;
pub(crate) mod entry;
pub(crate) mod retention;
pub(crate) mod sender;

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use sentry::protocol::Attachment;
use sentry::Envelope;

use crate::outbox::entry::State;

const DIR_NAME: &str = "sentry-outbox";

/// Runs outbox disk work on the blocking pool rather than the async executor.
pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work)
        .await
        .expect("outbox disk work panicked")
}

pub(crate) struct Outbox {
    root: PathBuf,
}

/// Every entry of the outbox kept in `data_dir` goes, held or queued, a
/// half-written or in-flight one included. It takes no `Outbox`, so that it
/// can clear what a build that had one left for a build that has none.
pub(crate) fn erase(data_dir: &Path) -> std::io::Result<()> {
    erase_root(&data_dir.join(DIR_NAME))
}

fn erase_root(root: &Path) -> std::io::Result<()> {
    [State::Held, State::Queued]
        .map(|state| erase_state(root, state))
        .into_iter()
        .collect()
}

/// Moved aside before it is emptied. A write or a drain running meanwhile
/// would otherwise add an entry mid-removal, failing it and leaving the rest
/// to be sent on the next launch; this way that entry fails to land instead.
fn erase_state(root: &Path, state: State) -> std::io::Result<()> {
    let dir = entry::state_dir(root, state);
    let aside = entry::erasing_dir(root, state);
    match std::fs::rename(&dir, &aside) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        moved => moved?,
    }
    std::fs::remove_dir_all(&aside)?;
    std::fs::create_dir_all(&dir)
}

impl Outbox {
    pub(crate) fn new(data_dir: &Path) -> Self {
        let outbox = Self {
            root: data_dir.join(DIR_NAME),
        };
        for state in [State::Held, State::Queued] {
            // An erase the process died in the middle of.
            let _ = std::fs::remove_dir_all(entry::erasing_dir(&outbox.root, state));
            let _ = std::fs::create_dir_all(entry::state_dir(&outbox.root, state));
        }
        entry::sweep(&outbox.root);
        retention::enforce(&outbox.root);
        outbox
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// User-approved: waiting only for a connection. Returns where it landed,
    /// so the caller can follow that one report's fate.
    pub(crate) fn enqueue(&self, envelope: &Envelope) -> anyhow::Result<PathBuf> {
        entry::write(&self.root, State::Queued, envelope)
    }

    /// Kept for the next launch to offer. Never sent without approval.
    pub(crate) fn hold(&self, envelope: &Envelope) -> anyhow::Result<()> {
        if self.has_held() {
            return Ok(());
        }
        entry::write(&self.root, State::Held, envelope)?;
        Ok(())
    }

    pub(crate) fn has_held(&self) -> bool {
        // `entry::validate` deletes what it cannot parse, so a corrupt crash
        // file stops being offered rather than prompting for an unsendable
        // report.
        entry::list(&self.root, State::Held)
            .iter()
            .any(|held| entry::validate(&held.path))
    }

    /// Returns where each approved crash now waits, oldest first.
    ///
    /// `attachments` join each crash here because the panic hook is synchronous
    /// and cannot read and redact the log tail itself.
    pub(crate) fn approve_held(&self, attachments: &[Attachment]) -> anyhow::Result<Vec<PathBuf>> {
        entry::list(&self.root, State::Held)
            .iter()
            .map(|held| entry::queue_with_attachments(&held.path, &self.root, attachments))
            .collect()
    }

    pub(crate) fn discard_held(&self) {
        for held in entry::list(&self.root, State::Held) {
            let _ = std::fs::remove_file(held.path);
        }
    }

    #[cfg(test)]
    pub(crate) fn erase(&self) -> std::io::Result<()> {
        erase_root(&self.root)
    }

    #[cfg(test)]
    pub(crate) fn queued(&self) -> Vec<entry::Entry> {
        entry::list(&self.root, State::Queued)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use sentry::protocol::{EnvelopeItem, Event};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn envelope(message: &str) -> Envelope {
        Event {
            message: Some(message.into()),
            ..Default::default()
        }
        .into()
    }

    #[test]
    fn an_enqueued_report_is_queued_for_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = Outbox::new(dir.path());

        outbox.enqueue(&envelope("feedback")).unwrap();

        assert_eq!(outbox.queued().len(), 1);
        assert!(!outbox.has_held());
    }

    #[test]
    fn a_held_crash_is_not_queued_until_it_is_approved() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = Outbox::new(dir.path());

        outbox.hold(&envelope("crash")).unwrap();

        assert!(outbox.has_held());
        assert!(outbox.queued().is_empty());

        outbox.approve_held(&[]).unwrap();

        assert!(!outbox.has_held());
        assert_eq!(outbox.queued().len(), 1);
    }

    fn log(filename: &str, text: &str) -> Attachment {
        Attachment {
            buffer: text.as_bytes().to_vec(),
            filename: filename.into(),
            content_type: Some("text/plain".into()),
            ty: None,
        }
    }

    fn attachments(path: &Path) -> Vec<(String, Vec<u8>)> {
        let stored = crate::testing::parsed(&entry::read(path).expect("unreadable entry"));
        stored
            .items()
            .filter_map(|item| match item {
                EnvelopeItem::Attachment(a) => Some((a.filename.clone(), a.buffer.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_approved_crash_carries_the_attachments() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = Outbox::new(dir.path());
        outbox.hold(&envelope("crash")).unwrap();

        let approved = outbox
            .approve_held(&[
                log("Dash Chat.log", "the crashed session\n"),
                log("notification-service.log", "a push\n"),
            ])
            .unwrap();

        assert_eq!(
            attachments(&approved[0]),
            [
                ("Dash Chat.log".into(), b"the crashed session\n".to_vec()),
                ("notification-service.log".into(), b"a push\n".to_vec()),
            ]
        );
    }

    #[test]
    fn a_failed_approval_leaves_the_crash_to_approve_again_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = Outbox::new(dir.path());
        outbox.hold(&envelope("crash")).unwrap();
        let held = entry::list(outbox.root(), State::Held).remove(0).path;
        let before = std::fs::read(&held).unwrap();

        // A file where `queued/` should be makes queueing fail.
        let queued = entry::state_dir(outbox.root(), State::Queued);
        std::fs::remove_dir_all(&queued).unwrap();
        std::fs::write(&queued, "").unwrap();
        assert!(outbox
            .approve_held(&[log("Dash Chat.log", "tail\n")])
            .is_err());
        assert_eq!(std::fs::read(&held).unwrap(), before);

        std::fs::remove_file(&queued).unwrap();
        let approved = outbox
            .approve_held(&[log("Dash Chat.log", "tail\n")])
            .unwrap();
        assert_eq!(attachments(&approved[0]).len(), 1);
        assert!(!outbox.has_held());
    }

    #[test]
    fn erasing_while_reports_are_written_never_fails_and_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = std::sync::Arc::new(Outbox::new(dir.path()));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writers: Vec<_> = (0..4)
            .map(|_| {
                let (outbox, stop) = (outbox.clone(), stop.clone());
                std::thread::spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        let _ = outbox.enqueue(&envelope("queued"));
                        let _ = outbox.hold(&envelope("crash"));
                    }
                })
            })
            .collect();

        for _ in 0..200 {
            outbox.erase().unwrap();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for writer in writers {
            writer.join().unwrap();
        }
        outbox.erase().unwrap();

        assert!(outbox.queued().is_empty());
        assert!(!outbox.has_held());
        let left: Vec<_> = std::fs::read_dir(outbox.root())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 2, "got: {left:?}");
    }

    #[test]
    fn only_one_crash_is_held_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = Outbox::new(dir.path());

        outbox.hold(&envelope("first")).unwrap();
        outbox.hold(&envelope("second")).unwrap();

        assert_eq!(entry::list(outbox.root(), entry::State::Held).len(), 1);
    }

    #[test]
    fn discarding_a_crash_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = Outbox::new(dir.path());
        outbox.hold(&envelope("crash")).unwrap();

        outbox.discard_held();

        assert!(!outbox.has_held());
        assert!(outbox.queued().is_empty());
    }

    #[test]
    fn an_unreadable_held_crash_is_no_crash() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = Outbox::new(dir.path());
        outbox.hold(&envelope("crash")).unwrap();
        let held = entry::list(outbox.root(), State::Held);
        std::fs::write(&held[0].path, "half an envelope").unwrap();

        assert!(!outbox.has_held());
        assert!(!held[0].path.exists());
    }

    #[test]
    fn constructing_sweeps_what_a_dead_process_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        let queued = entry::state_dir(&dir.path().join(DIR_NAME), entry::State::Queued);
        std::fs::create_dir_all(&queued).unwrap();
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let in_flight = queued.join(format!("{millis:013}-abc.envelope.sending"));
        let file = std::fs::File::create(&in_flight).unwrap();
        envelope("interrupted").to_writer(&file).unwrap();
        drop(file);

        let outbox = Outbox::new(dir.path());

        assert_eq!(outbox.queued().len(), 1);
        assert!(!in_flight.exists());
    }
}
