use dashchat_node::stores::Undecryptable;
use dashchat_node::{DeviceId, Node, OpReference, Payload, SeqNum, TopicId};
use p2panda::operation::Header;
use p2panda::{Hash, VerifyingKey};
use p2panda_auth::group::GroupAction;
use p2panda_core::cbor::decode_cbor;
use p2panda_core::Timestamp;
use p2panda_spaces::SpacesArgs;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tauri::State;

use crate::node::{AppNodeManager, FrontendTopic};

/// Serialize a `Timestamp` (microseconds) as milliseconds since the UNIX epoch
/// so JS can pass it straight to `new Date(ms)`.
fn serialize_timestamp_as_millis<S: Serializer>(ts: &Timestamp, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u64(u64::from(*ts) / 1_000)
}

fn deserialize_timestamp_from_millis<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Timestamp, D::Error> {
    let millis = u64::deserialize(d)?;
    Ok(Timestamp::new(millis * 1_000))
}

#[derive(Debug, Serialize, Deserialize, Eq, PartialEq, Clone)]
pub struct SimplifiedOperation {
    pub hash: Hash,
    pub header: SimplifiedHeader,
    pub body: Option<serde_json::Value>,
    /// What payloads name this operation by. Kept when the body is deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<OpReference>,
    /// The operation has a payload, which does not decrypt.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undecryptable: bool,
}

// #[derive(Debug, Eq, PartialEq, Clone, Serialize, Deserialize)]
// pub struct SimplifiedSpacesOperation {
//     // hash: Hash,
//     pub header: SimplifiedHeader,
//     pub events: Vec<Event<ChatId, TestConditions>>,
// }

#[derive(Debug, Serialize, Deserialize, Eq, PartialEq, Clone)]
pub struct SimplifiedHeader {
    /// Author of this operation.
    verifying_key: VerifyingKey,

    /// Milliseconds since the UNIX epoch when the operation was created.
    #[serde(
        serialize_with = "serialize_timestamp_as_millis",
        deserialize_with = "deserialize_timestamp_from_millis"
    )]
    timestamp: Timestamp,

    /// Number of operations this author has published to this log, begins with 0 and is always
    /// incremented by 1 with each new operation by the same author.
    seq_num: SeqNum,

    /// Hash of the previous operation of the same author and log. Can be omitted if first
    /// operation in log.
    backlink: Option<Hash>,

    /// List of hashes of the operations we refer to as the "previous" ones. These are operations
    /// from other authors. Can be left empty if no partial ordering is required or no other
    /// author has been observed yet.
    previous: Vec<Hash>,

    topic_id: FrontendTopic,

    /// The log this operation belongs to, which is what mailbox sync state is keyed by.
    log_id: dashchat_node::LogId,

    /// p2panda-auth group-control extension, when this operation is a group action
    /// (Create / Add / Remove / Promote / Demote) rather than a chat payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    auth: Option<AuthData>,
}

/// Group control data read by the frontend.
#[derive(Debug, Serialize, Deserialize, Eq, PartialEq, Clone)]
pub struct AuthData {
    pub group_id: VerifyingKey,
    pub action: GroupAction<VerifyingKey, ()>,
    pub dependencies: Vec<Hash>,
}

impl AuthData {
    fn from_spaces_args(args: &SpacesArgs<()>) -> Option<Self> {
        match args {
            SpacesArgs::Group {
                group_id,
                group_action,
                auth_dependencies,
            } => Some(AuthData {
                group_id: *group_id,
                action: group_action.clone(),
                dependencies: auth_dependencies.clone(),
            }),
            _ => None,
        }
    }
}

impl SimplifiedHeader {
    /// Convert a p2panda::Header into a SimplifiedHeader.
    ///
    /// As a p2panda::Header does not contain the raw topic (only the hashed representation in the
    /// form of a LogId) we need to pass this in as a separate argument.
    pub fn from_header(topic: FrontendTopic, header: Header) -> Self {
        let spaces_args = header.extensions.spaces_args(None);
        let auth = spaces_args.as_ref().and_then(AuthData::from_spaces_args);
        let previous = spaces_args
            .as_ref()
            .map(SpacesArgs::dependencies)
            .unwrap_or_default();

        SimplifiedHeader {
            verifying_key: header.verifying_key,
            timestamp: header.extensions.timestamp(),
            seq_num: header.seq_num,
            backlink: header.backlink,
            previous,
            topic_id: topic,
            log_id: header.extensions.log_id().into(),
            auth,
        }
    }
}

// pub fn decode_spaces_args(spaces_args: SpacesArgs) -> Result<Option<serde_json::Value>, String> {
//     match spaces_args {
//         p2panda_spaces::SpacesArgs::Application {
//             space_id,
//             space_dependencies,
//             group_secret_id,
//             nonce,
//             ciphertext,
//         } => {
//             todo!()
//         }
//         // p2panda_spaces::SpacesArgs::Auth { control_message, auth_dependencies } => {

//         // },
//         _ => todo!(),
//     }
// }

// pub fn decode_body(body: Body) -> Result<serde_json::Value, String> {
//     let _bytes = body.to_bytes();
//     // let Ok(Payload::Space(args)) = decode_cbor(&bytes[..]) else {
//     //     return Ok(decode_cbor(&bytes[..]).map_err(|err| format!("{err:?}"))?);
//     // };

//     let values: Vec<serde_json::Value> = vec![];

//     // if let Some(value) = decode_spaces_args(args)? {
//     //     values.push(value);
//     // }

//     Ok(serde_json::Value::Array(values))
// }

/// The payload as the frontend reads it. `None` for an inbox message this
/// device neither sent nor was sent. Only an inbox message needs `node`.
fn readable_payload(
    node: Option<&Node>,
    topic: TopicId,
    author: DeviceId,
    payload: Payload,
) -> anyhow::Result<Option<serde_json::Value>> {
    let Payload::Inbox(sealed) = &payload else {
        return Ok(Some(serde_json::to_value(payload)?));
    };
    let node = node.ok_or_else(|| anyhow::anyhow!("no node to open an inbox message with"))?;
    let Some(readable) = node.readable_inbox_message(topic, author, sealed) else {
        return Ok(None);
    };
    Ok(Some(
        serde_json::json!({ "type": "Inbox", "payload": readable }),
    ))
}

pub fn simplify(
    node: Option<&Node>,
    topic: TopicId,
    hash: Hash,
    header: Header,
    body: Result<Option<p2panda_core::Body>, Undecryptable>,
    reference: Option<OpReference>,
) -> anyhow::Result<SimplifiedOperation> {
    let has_payload = !matches!(body, Ok(None));
    let body = match body {
        Ok(Some(b)) => {
            let payload: Payload = decode_cbor(&b.to_bytes()[..])?;
            readable_payload(node, topic, header.verifying_key.into(), payload)?
        }
        Ok(None) | Err(_) => None,
    };

    let operation = SimplifiedOperation {
        hash,
        undecryptable: has_payload && body.is_none(),
        header: SimplifiedHeader::from_header(topic.into(), header),
        body,
        reference,
    };

    Ok(operation)
}

impl SimplifiedOperation {
    /// The operation as one of the topic the frontend names `topic`.
    pub fn in_topic(mut self, topic: FrontendTopic) -> Self {
        self.header.topic_id = topic;
        self
    }
}

/// Where the operations of what the frontend named as `topic` live.
async fn topic_of(node: &Node, topic: FrontendTopic) -> Result<TopicId, String> {
    topic
        .topic(node)
        .await
        .map_err(|err| format!("Failed to resolve the topic: {err:?}"))
}

#[tauri::command]
pub async fn get_log(
    topic_id: FrontendTopic,
    author: DeviceId,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<SimplifiedOperation>, String> {
    let node = app_node_manager.get().await?;
    let named_topic_id = topic_id;
    let topic_id = topic_of(&node, topic_id).await?;
    let log_id = node
        .app_message_log_id(topic_id)
        .await
        .map_err(|e| format!("Failed to resolve the message log: {e:?}"))?;
    let log = node
        .op_store
        .get_log(&author, &log_id, None)
        .await
        .map_err(|e| format!("Failed to get log: {e:?}"))?;

    let mut references = node
        .recorded_op_references(topic_id)
        .await
        .map_err(|err| format!("{err:?}"))?;

    let mut simplified_log = Vec::with_capacity(log.len());
    for op in log {
        // Only processing records a reference, and the frontend keeps the copy
        // of an operation it was served first, even one served before then.
        let reference = references.remove(&op.hash).or_else(|| match &op.body {
            Ok(Some(body)) => Some(OpReference::of_op(&op.header, &body.to_bytes())),
            Ok(None) | Err(_) => None,
        });
        let simplified = simplify(
            Some(&node),
            topic_id,
            op.hash,
            op.header,
            op.body,
            reference,
        )
        .map_err(|err| format!("{err:?}"))?;
        simplified_log.push(simplified.in_topic(named_topic_id));
    }

    Ok(simplified_log)
}

/// What was written into a direct chat before its contact request was
/// accepted, read as operations of the chat: the logs they sit in belong to
/// an inbox, so `get_log` does not serve them. A deleted one has no body.
#[tauri::command]
pub async fn get_preaccept_ops(
    chat_id: FrontendTopic,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<SimplifiedOperation>, String> {
    let node = app_node_manager.get().await?;
    let named_chat_id = chat_id;
    let chat_id = node
        .chat_id_of(chat_id.0)
        .await
        .map_err(|err| format!("{err:?}"))?;
    let ops = node
        .preaccept_chat_ops(chat_id)
        .await
        .map_err(|e| format!("Failed to get preaccept operations: {e:?}"))?;

    let mut simplified_ops = Vec::with_capacity(ops.len());
    for (header, op) in ops {
        let hash = header.hash();
        let recorded = node
            .recorded_op_reference(chat_id.into(), hash)
            .await
            .map_err(|err| format!("{err:?}"))?;
        let reference = recorded.or_else(|| {
            op.as_ref()
                .map(|op| OpReference::of_op(&header, &op.plaintext))
        });
        let body = op
            .map(|op| serde_json::to_value(Payload::Chat(op.payload)))
            .transpose()
            .map_err(|err| format!("{err:?}"))?;
        simplified_ops.push(SimplifiedOperation {
            hash,
            header: SimplifiedHeader::from_header(named_chat_id, header),
            body,
            reference,
            undecryptable: false,
        });
    }

    Ok(simplified_ops)
}

#[tauri::command]
pub async fn get_authors(
    topic_id: FrontendTopic,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<std::collections::HashSet<DeviceId>, String> {
    let node = app_node_manager.get().await?;
    let topic_id = topic_of(&node, topic_id).await?;
    let log_id = node
        .app_message_log_id(topic_id)
        .await
        .map_err(|e| format!("Failed to resolve the message log: {e:?}"))?;
    let authors = node
        .op_store
        .get_authors(log_id)
        .await
        .map_err(|e| format!("Failed to get log: {e:?}"))?;
    Ok(authors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p2panda::operation::{Extensions, LogId};
    use p2panda::SigningKey;
    use p2panda_auth::group::GroupMember;
    use p2panda_auth::Access;

    #[test]
    fn group_control_op_exposes_the_old_groups_args_shape() {
        let topic = TopicId::random();
        let signing_key = SigningKey::from_bytes(&[1u8; 32]);
        let member = SigningKey::from_bytes(&[2u8; 32]).verifying_key();
        let dependency = Hash::digest(b"dependency");
        let args = SpacesArgs::Group {
            group_id: signing_key.verifying_key(),
            group_action: GroupAction::Add {
                member: GroupMember::Individual(member),
                access: Access::write(),
            },
            auth_dependencies: vec![dependency],
        };
        let header = Header::builder().build(
            &signing_key,
            Extensions::builder(LogId::from_topic(topic)).build_space(args.into()),
        );

        let simplified = SimplifiedHeader::from_header(topic.into(), header);
        let json = serde_json::to_value(&simplified).unwrap();

        assert_eq!(json["previous"], serde_json::json!([dependency]));
        assert_eq!(
            json["auth"]["group_id"],
            serde_json::json!(signing_key.verifying_key())
        );
        assert_eq!(
            json["auth"]["dependencies"],
            serde_json::json!([dependency])
        );
        assert_eq!(
            json["auth"]["action"]["Add"]["member"]["Individual"],
            serde_json::json!(member)
        );
    }

    #[test]
    fn plain_op_has_no_auth() {
        let topic = TopicId::random();
        let header = Header::builder().build(
            &SigningKey::from_bytes(&[1u8; 32]),
            Extensions::builder(LogId::from_topic(topic)).build(),
        );

        let json =
            serde_json::to_value(SimplifiedHeader::from_header(topic.into(), header)).unwrap();

        assert_eq!(json["previous"], serde_json::json!([]));
        assert!(json.get("auth").is_none());
    }
}
