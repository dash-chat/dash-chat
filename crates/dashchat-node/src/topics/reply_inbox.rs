//! A reply inbox: the private inbox a scanner mints while scanning a code,
//! where the code's owner writes the acceptance.

use p2panda::operation::LogId;

use crate::TopicId;

const CONTACT_ACCEPTS_LOG_PATH: &str = "/contact_accepts/v1";

/// The logs a reply inbox has: one, of `Sealed<ContactRequestAccept>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyInboxLog {
    ContactAccepts,
}

impl ReplyInboxLog {
    pub fn parse(inbox: impl Into<TopicId>, log_id: LogId) -> Option<Self> {
        (Self::ContactAccepts.log_id(inbox) == log_id).then_some(Self::ContactAccepts)
    }

    pub fn path(&self) -> &'static str {
        CONTACT_ACCEPTS_LOG_PATH
    }

    pub fn log_id(&self, inbox: impl Into<TopicId>) -> LogId {
        LogId::from_topic_and_path(inbox.into(), self.path())
    }
}
