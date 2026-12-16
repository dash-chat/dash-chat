//! The logs of the three space topic types. Each has one: the space's
//! application log, where p2panda keeps what is published into the space
//! apart from the space's control logs. A plain operation written to the
//! space's topic sits in another log and is not part of the space.

use crate::topic::application_log_id;
use p2panda::operation::LogId;

use crate::TopicId;

macro_rules! space_log {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            Actions,
        }

        impl $name {
            pub fn parse(space: impl Into<TopicId>, log_id: LogId) -> Option<Self> {
                (Self::Actions.log_id(space) == log_id).then_some(Self::Actions)
            }

            pub fn log_id(&self, space: impl Into<TopicId>) -> LogId {
                application_log_id(space.into())
            }
        }
    };
}

space_log!(
    /// The logs a direct chat has: one, of `DirectChatAction`.
    DirectChatLog
);
space_log!(
    /// The logs a group chat has: one, of `GroupChatAction`.
    GroupChatLog
);
space_log!(
    /// The logs a device group has: one, of `DeviceGroupAction`.
    DeviceGroupLog
);
