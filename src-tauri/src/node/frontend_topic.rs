use std::fmt;
use std::str::FromStr;

use dashchat_node::{ChatId, ChatRef, Node, TopicId};
use serde::{Deserialize, Serialize};

const DIRECT_CHAT_PREFIX: &str = "direct:";

/// How the frontend names a topic. A direct chat is `direct:` and the device
/// it is with, which stays its name when its operations move to a space on
/// the acceptance of its contact request. Any other topic is its id.
///
/// This type helps notate places where a plain topic needs to be converted
/// to a chat reference for display in the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct FrontendTopic(pub ChatRef);

impl FrontendTopic {
    /// The name of the topic `topic`.
    pub async fn of(node: &Node, topic: TopicId) -> anyhow::Result<Self> {
        Ok(Self(node.chat_ref(topic).await?))
    }

    /// The topic the operations of what this names live under now.
    pub async fn topic(self, node: &Node) -> anyhow::Result<TopicId> {
        Ok(node.chat_id_of(self.0).await?.into())
    }

    /// The bytes of the device or the topic this names.
    #[cfg_attr(not(mobile), allow(dead_code))]
    pub fn as_bytes(&self) -> &[u8; 32] {
        match &self.0 {
            ChatRef::Direct(peer) => peer.as_bytes(),
            ChatRef::Group(chat) => chat.as_bytes(),
        }
    }
}

impl From<TopicId> for FrontendTopic {
    fn from(topic: TopicId) -> Self {
        Self(ChatRef::Group(ChatId::from_topic_id(topic)))
    }
}

impl fmt::Display for FrontendTopic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            ChatRef::Direct(peer) => write!(f, "{DIRECT_CHAT_PREFIX}{}", peer.to_hex()),
            ChatRef::Group(chat) => write!(f, "{chat}"),
        }
    }
}

impl FromStr for FrontendTopic {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.strip_prefix(DIRECT_CHAT_PREFIX) {
            Some(peer) => Self(ChatRef::Direct(peer.parse()?)),
            None => TopicId::from_str(s)?.into(),
        })
    }
}

impl From<FrontendTopic> for String {
    fn from(topic: FrontendTopic) -> Self {
        topic.to_string()
    }
}

impl TryFrom<String> for FrontendTopic {
    type Error = anyhow::Error;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashchat_node::DeviceId;

    #[test]
    fn a_frontend_topic_reads_back_as_it_was_written() {
        let peer = DeviceId::from(p2panda::SigningKey::generate().verifying_key());
        let direct = FrontendTopic(ChatRef::Direct(peer));
        let group = FrontendTopic::from(TopicId::random());

        assert_eq!(
            serde_json::to_value(direct).unwrap(),
            serde_json::json!(format!(
                "direct:{}",
                serde_json::json!(peer).as_str().unwrap()
            ))
        );
        assert_eq!(
            serde_json::to_value(group).unwrap(),
            serde_json::to_value(group.0).unwrap()["payload"]
        );
        for topic in [direct, group] {
            let written = serde_json::to_value(topic).unwrap();
            assert_eq!(
                serde_json::from_value::<FrontendTopic>(written).unwrap(),
                topic
            );
        }
    }
}
