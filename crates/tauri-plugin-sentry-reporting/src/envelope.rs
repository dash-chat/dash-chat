use sentry::protocol::{Event, Log, TraceContext};
use sentry::types::protocol::latest::TraceId;
use sentry::Envelope;

use crate::logs;
use crate::state::SentryState;

pub(crate) fn build_envelope(
    state: &SentryState,
    mut event: Event<'static>,
    logs: Vec<Log>,
) -> Option<Envelope> {
    let trace_id = TraceId::default();
    event.contexts.insert(
        "trace".into(),
        TraceContext {
            trace_id,
            ..Default::default()
        }
        .into(),
    );

    let mut event = state.client.prepare_event(event, None)?;
    // After `prepare_event`, whose redaction would take an email address out.
    if let Some(email) = state.contact_email() {
        event.user.get_or_insert_with(Default::default).email = Some(email);
    }

    let mut envelope: Envelope = event.into();
    if !logs.is_empty() {
        envelope.add_item(logs::envelope_item(logs, trace_id));
    }
    Some(envelope)
}

#[cfg(test)]
mod tests {
    use super::*;

    use sentry::protocol::{EnvelopeItem, ItemContainer};

    use crate::testing::{config, log_saying, plugin, CONTACT_EMAIL};

    #[test]
    fn a_report_carries_the_event_and_the_logs_on_its_trace() {
        let dir = tempfile::tempdir().unwrap();
        let state = plugin(dir.path());

        let envelope = build_envelope(&state, Event::default(), vec![log_saying("connecting")])
            .expect("before_send dropped the event");

        let event = envelope.event().expect("no event in the envelope");
        let sentry::protocol::Context::Trace(event_trace) = event
            .contexts
            .get("trace")
            .expect("no trace context on the event")
        else {
            panic!("the trace context is not a trace");
        };
        let logs = envelope
            .items()
            .find_map(|item| match item {
                EnvelopeItem::ItemContainer(ItemContainer::Logs(logs)) => Some(logs),
                _ => None,
            })
            .expect("no logs container");
        assert!(logs
            .iter()
            .all(|log| log.trace_id == Some(event_trace.trace_id)));
        assert!(event.user.is_none());
    }

    #[test]
    fn a_report_carries_the_contact_email_and_no_other_address() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config(dir.path());
        config
            .redact
            .push(regex::Regex::new(r"[\w.+-]+@[\w-]+(\.[\w-]+)+").unwrap());
        crate::contact_email::save(dir.path(), Some(CONTACT_EMAIL)).unwrap();
        let state = SentryState::new(config);
        let mut event = Event {
            message: Some("failed for friend@example.org".into()),
            ..Default::default()
        };
        event
            .extra
            .insert("stack".into(), "at other@example.org".into());

        let envelope = build_envelope(&state, event, vec![]).expect("before_send dropped it");

        let event = envelope.event().expect("no event in the envelope");
        assert_eq!(
            event.user.as_ref().and_then(|user| user.email.as_deref()),
            Some(CONTACT_EMAIL)
        );
        assert_eq!(event.message.as_deref(), Some("failed for [REDACTED]"));
        assert_eq!(event.extra["stack"], "at [REDACTED]");
    }
}
