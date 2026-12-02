use std::io::Write;

use anyhow::Context;
use base64::prelude::*;
use sentry::protocol::{Attachment, Event, Level};
use sentry::Envelope;
use serde::Deserialize;
use serde_json::json;

use crate::attachment;
use crate::state::{SendOutcome, Sentry, SentryState};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Feedback {
    pub reason: String,
    pub message: String,
    pub screenshots: Vec<Screenshot>,
    pub include_logs: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    pub content_type: String,
    /// Base64 rather than bytes: a JSON number array costs the webview ~8
    /// bytes per byte and the parsed `serde_json::Value` ~30.
    pub base64: String,
}

#[tauri::command]
pub(crate) async fn send_feedback(
    state: Sentry<'_>,
    feedback: Feedback,
) -> Result<SendOutcome, String> {
    let envelope = build_feedback(&state, feedback)
        .await
        .map_err(|err| err.to_string())?;
    state.send(envelope).await.map_err(|err| err.to_string())
}

async fn build_feedback(state: &SentryState, feedback: Feedback) -> anyhow::Result<Envelope> {
    let mut event = Event {
        message: Some(feedback.message),
        level: Level::Info,
        ..Default::default()
    };
    event.tags.insert("reason".into(), feedback.reason);
    let event = state
        .client
        .prepare_event(event, None)
        .context("the feedback could not be redacted")?;

    let mut attachments = Vec::new();
    for (i, screenshot) in feedback.screenshots.into_iter().enumerate() {
        let bytes = BASE64_STANDARD
            .decode(&screenshot.base64)
            .context("the screenshot is not base64")?;
        attachments.push(Attachment {
            filename: format!(
                "screenshot-{}.{}",
                i + 1,
                extension(&screenshot.content_type)
            ),
            buffer: bytes,
            content_type: Some(screenshot.content_type),
            ty: None,
        });
    }
    if feedback.include_logs {
        attachments.extend(
            attachment::build_logs_attachments(&state.redact, &state.log_attachment_dirs()).await,
        );
    }

    feedback_envelope(event, state.contact_email(), &attachments)
}

fn extension(content_type: &str) -> &'static str {
    match content_type {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "bin",
    }
}

/// Written out by hand because the Rust SDK has no feedback item
fn feedback_envelope(
    mut event: Event<'static>,
    contact_email: Option<String>,
    attachments: &[Attachment],
) -> anyhow::Result<Envelope> {
    let event_id = event.event_id;
    let message = event.message.take().unwrap_or_default();
    let mut payload = serde_json::to_value(event)?;
    payload["contexts"]["feedback"] = json!({ "message": message });
    // After the event's redaction, which would take an email address out.
    if let Some(email) = contact_email {
        payload["contexts"]["feedback"]["contact_email"] = json!(email);
        payload["user"]["email"] = json!(email);
    }
    let payload = serde_json::to_vec(&payload)?;

    let mut bytes = Vec::new();
    writeln!(bytes, r#"{{"event_id":"{}"}}"#, event_id.simple())?;
    writeln!(bytes, r#"{{"type":"feedback","length":{}}}"#, payload.len())?;
    bytes.extend_from_slice(&payload);
    writeln!(bytes)?;
    for attachment in attachments {
        attachment.to_writer(&mut bytes)?;
        writeln!(bytes)?;
    }
    Ok(Envelope::from_bytes_raw(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;

    use tauri::async_runtime::block_on;

    use crate::testing::{config, plugin, CONTACT_EMAIL};

    fn screenshot() -> Screenshot {
        Screenshot {
            content_type: "image/jpeg".into(),
            base64: BASE64_STANDARD.encode(b"\xff\xd8\xff"),
        }
    }

    fn sent(state: &SentryState, include_logs: bool, screenshots: Vec<Screenshot>) -> String {
        let feedback = Feedback {
            reason: "bug".into(),
            message: "it dropped my photo, token secret-abc123".into(),
            screenshots,
            include_logs,
        };
        serialized(state, feedback)
    }

    fn serialized(state: &SentryState, feedback: Feedback) -> String {
        let envelope = block_on(build_feedback(state, feedback)).expect("no envelope built");
        let mut bytes = Vec::new();
        envelope.to_writer(&mut bytes).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[test]
    fn a_feedback_carries_only_what_was_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.log"), "a line\n").unwrap();
        let state = plugin(dir.path());

        let both = sent(&state, true, vec![screenshot(), screenshot()]);
        assert!(
            both.contains(r#"{"type":"feedback","length":"#),
            "got: {both}"
        );
        assert!(
            both.contains(r#""feedback":{"message":"it dropped my photo, token [REDACTED]"}"#),
            "got: {both}"
        );
        // Required of every feedback, and what tells Sentry which build it is.
        assert!(both.contains(r#""platform":"native""#), "got: {both}");
        assert!(
            both.contains(r#""release":"dash-chat@0.0.0""#),
            "got: {both}"
        );
        assert!(both.contains(r#""reason":"bug""#), "got: {both}");
        assert!(
            both.contains(r#""filename":"screenshot-1.jpg""#),
            "got: {both}"
        );
        assert!(
            both.contains(r#""filename":"screenshot-2.jpg""#),
            "got: {both}"
        );
        assert!(both.contains("a line"), "got: {both}");

        let neither = sent(&state, false, vec![]);
        assert!(
            !neither.contains(r#""type":"attachment""#),
            "got: {neither}"
        );
        assert!(!neither.contains("contact_email"), "got: {neither}");
        assert!(!neither.contains(r#""user""#), "got: {neither}");
    }

    #[test]
    fn a_feedback_carries_the_contact_email_and_no_other_address() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.log"), "mail from other@example.org\n").unwrap();
        let mut config = config(dir.path());
        config
            .redact
            .push(regex::Regex::new(r"[\w.+-]+@[\w-]+(\.[\w-]+)+").unwrap());
        crate::contact_email::save(dir.path(), Some(CONTACT_EMAIL)).unwrap();
        let state = SentryState::new(config);

        let sent = serialized(
            &state,
            Feedback {
                reason: "bug".into(),
                message: "write to friend@example.org or me@example.org".into(),
                screenshots: vec![],
                include_logs: true,
            },
        );

        assert!(
            sent.contains(&format!(r#""contact_email":"{CONTACT_EMAIL}""#)),
            "got: {sent}"
        );
        assert!(
            sent.contains(&format!(r#""user":{{"email":"{CONTACT_EMAIL}"}}"#)),
            "got: {sent}"
        );
        assert!(
            sent.contains(r#""message":"write to [REDACTED] or [REDACTED]""#),
            "got: {sent}"
        );
        assert!(sent.contains("mail from [REDACTED]"), "got: {sent}");
        assert_eq!(sent.matches(CONTACT_EMAIL).count(), 2, "got: {sent}");
    }

    #[test]
    fn a_screenshot_of_an_unknown_type_gets_a_neutral_extension() {
        let state = plugin(Path::new("/nonexistent"));
        let pdf = Screenshot {
            content_type: "application/pdf".into(),
            ..screenshot()
        };
        let sent = sent(&state, false, vec![pdf]);
        assert!(
            sent.contains(r#""filename":"screenshot-1.bin""#),
            "got: {sent}"
        );
    }

    #[test]
    fn a_missing_log_is_no_attachment() {
        let state = plugin(Path::new("/nonexistent"));

        let sent = sent(&state, true, vec![]);

        assert!(
            sent.contains(r#"{"type":"feedback","length":"#),
            "got: {sent}"
        );
        assert!(!sent.contains(r#""type":"attachment""#), "got: {sent}");
    }
}
