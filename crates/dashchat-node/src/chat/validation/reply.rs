use serde::Serialize;
use thiserror::Error;

/// Why a reply annotation on a message is considered invalid.
///
/// The receiver ignores the reply annotation (but never the message carrying it),
/// and does not enforce [`ReplyError::NotLatestEdit`] (the replier may honestly not have
/// known of a later edit).
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize)]
#[serde(tag = "kind", content = "message")]
pub enum ReplyError {
    // XXX: This is only possible because we can't tap into p2panda's partial ordering yet,
    //      and when it does strike it can be nondeterministic!
    //      Once we have custom p2panda processors this goes away.
    #[error("the message being replied to could not be found in this chat")]
    TargetNotFound,

    #[error("only messages and their edits can be replied to")]
    TargetNotRepliable,

    #[error("the message being replied to has been deleted")]
    TargetDeleted,

    #[error("a reply must target the most recent edit of a message")]
    NotLatestEdit,
}

/// A received reply that passed validation, exposed for tests.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidReply {
    /// Hash of the message operation carrying the reply.
    pub op_hash: p2panda::Hash,
    /// Hash of the operation it replies to.
    pub target: p2panda::Hash,
    /// The reply's own text content.
    pub text: String,
}
