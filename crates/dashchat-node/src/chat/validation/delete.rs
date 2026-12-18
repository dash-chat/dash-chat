use serde::Serialize;
use thiserror::Error;

use super::edit::EDIT_WINDOW_MICROS;

/// The window during which a message may be deleted for everyone, measured from
/// the original message timestamp. Matches the edit window (24h in µs).
pub const DELETE_WINDOW_MICROS: u64 = EDIT_WINDOW_MICROS;

/// Why a delete operation is considered invalid (not allowed to be applied).
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize)]
#[serde(tag = "kind", content = "message")]
pub enum DeleteError {
    #[error("the message being deleted could not be found in this chat")]
    TargetNotFound,

    #[error("only messages and their edits can be deleted")]
    TargetNotDeletable,

    #[error("a message can only be deleted by its original author")]
    NotAuthor,

    #[error("a delete must target the most recent edit of a message")]
    NotLatestEdit,

    #[error("a delete must cover the entire edit chain of a message")]
    IncompleteChain,

    #[error("this message is already deleted")]
    AlreadyDeleted,

    #[error("the delete window for this message has expired")]
    WindowExpired,
}
