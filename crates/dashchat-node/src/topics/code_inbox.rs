//! A code inbox: the inbox a QR code names. Whoever scans the code writes
//! there, sealed to the code's owner.

use p2panda::operation::LogId;

use crate::{ChatAction, ContactRequest, DeviceId, Sealed, SealedEnvelope, TopicId};

const CONTACT_REQUESTS_LOG_PATH: &str = "/contact_requests/v1";

/// The logs a code inbox has. The log an operation sits in says what its
/// sealed value holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeInboxLog {
    /// Where each device writes its contact requests.
    ContactRequests,
    /// What `sender` writes to the inbox's owner before the two are contacts.
    Preaccept { sender: DeviceId },
}

/// A code inbox's sealed value, as what its log says it holds.
pub enum CodeInboxEntry {
    ContactRequest(Sealed<ContactRequest>),
    Preaccept(Sealed<ChatAction>),
}

impl CodeInboxLog {
    /// The log of `inbox` that `log_id` names, for an operation by `author`.
    /// A preaccept log is only ever its sender's to write.
    pub fn parse(inbox: impl Into<TopicId>, author: DeviceId, log_id: LogId) -> Option<Self> {
        let inbox = inbox.into();
        [Self::ContactRequests, Self::Preaccept { sender: author }]
            .into_iter()
            .find(|log| log.log_id(inbox) == log_id)
    }

    pub fn path(&self) -> String {
        match self {
            Self::ContactRequests => CONTACT_REQUESTS_LOG_PATH.into(),
            Self::Preaccept { sender } => format!("/preaccept/v1/{}", sender.to_hex()),
        }
    }

    pub fn log_id(&self, inbox: impl Into<TopicId>) -> LogId {
        LogId::from_topic_and_path(inbox.into(), &self.path())
    }

    pub fn entry(&self, envelope: SealedEnvelope) -> CodeInboxEntry {
        match self {
            Self::ContactRequests => CodeInboxEntry::ContactRequest(envelope.typed()),
            Self::Preaccept { .. } => CodeInboxEntry::Preaccept(envelope.typed()),
        }
    }
}

impl CodeInboxEntry {
    pub fn log(&self, author: DeviceId) -> CodeInboxLog {
        match self {
            Self::ContactRequest(_) => CodeInboxLog::ContactRequests,
            Self::Preaccept(_) => CodeInboxLog::Preaccept { sender: author },
        }
    }

    pub fn envelope(self) -> SealedEnvelope {
        match self {
            Self::ContactRequest(sealed) => sealed.envelope(),
            Self::Preaccept(sealed) => sealed.envelope(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InboxId;

    #[test]
    fn a_preaccept_log_is_one_per_sender_and_inbox() {
        let device =
            |n: u8| DeviceId::from(p2panda::SigningKey::from_bytes(&[n; 32]).verifying_key());
        let (alice, bobbi) = (device(1), device(2));
        let inbox = InboxId::random();
        let log = |sender| CodeInboxLog::Preaccept { sender };

        assert_eq!(log(alice).log_id(inbox), log(alice).log_id(inbox));
        assert_ne!(log(alice).log_id(inbox), log(bobbi).log_id(inbox));
        assert_ne!(
            log(alice).log_id(inbox),
            log(alice).log_id(InboxId::random())
        );
        assert_ne!(
            log(alice).log_id(inbox),
            CodeInboxLog::ContactRequests.log_id(inbox)
        );
    }

    #[test]
    fn a_log_parses_back_and_a_preaccept_log_only_for_its_sender() {
        let device =
            |n: u8| DeviceId::from(p2panda::SigningKey::from_bytes(&[n; 32]).verifying_key());
        let (alice, bobbi) = (device(1), device(2));
        let inbox = InboxId::random();
        let preaccept = CodeInboxLog::Preaccept { sender: alice };

        assert_eq!(
            CodeInboxLog::parse(inbox, alice, preaccept.log_id(inbox)),
            Some(preaccept)
        );
        assert_eq!(
            CodeInboxLog::parse(inbox, bobbi, preaccept.log_id(inbox)),
            None
        );
        assert_eq!(
            CodeInboxLog::parse(inbox, bobbi, CodeInboxLog::ContactRequests.log_id(inbox)),
            Some(CodeInboxLog::ContactRequests)
        );
        assert_eq!(
            CodeInboxLog::parse(
                inbox,
                alice,
                crate::ReplyInboxLog::ContactAccepts.log_id(inbox)
            ),
            None
        );
    }
}
