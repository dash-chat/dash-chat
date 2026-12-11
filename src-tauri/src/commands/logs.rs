use dashchat_node::stores::Undecryptable;
use dashchat_node::{
    ChatId, DeviceGroupPayload, DeviceId, Node, OpReference, Payload, SeqNum, StableChatId, TopicId,
};
use p2panda::operation::Header;
use p2panda::{Hash, VerifyingKey};
use p2panda_auth::group::GroupAction;
use p2panda_core::cbor::decode_cbor;
use p2panda_core::Timestamp;
use p2panda_spaces::SpacesArgs;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tauri::State;

use crate::node::AppNodeManager;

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

    topic_id: TopicId,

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
    pub fn from_header(topic: TopicId, header: Header) -> Self {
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
        header: SimplifiedHeader::from_header(topic, header),
        body,
        reference,
    };

    Ok(operation)
}

/// The operation with the chat it refers to named by the id the frontend
/// knows that chat by. Our device group names a direct chat by its space,
/// since that is what our other devices have to find.
pub async fn naming_chats_stably(
    node: &Node,
    mut operation: SimplifiedOperation,
) -> anyhow::Result<SimplifiedOperation> {
    let Some(body) = operation.body.as_mut() else {
        return Ok(operation);
    };
    if body["type"] != "DeviceGroup" {
        return Ok(operation);
    }
    let (field, chat) = match serde_json::from_value(body["payload"].clone())? {
        DeviceGroupPayload::AddContact {
            direct_chat_topic_id,
            ..
        } => ("direct_chat_topic_id", direct_chat_topic_id),
        DeviceGroupPayload::ReadMessages(read) => ("chat_id", read.chat_id),
        DeviceGroupPayload::DeleteForMe(delete) => ("chat_id", delete.chat_id),
        _ => return Ok(operation),
    };
    let stable = node.stable_chat_id(chat.into()).await?;
    body["payload"]["payload"][field] = serde_json::to_value(stable)?;
    Ok(operation)
}

/// Where the operations of what the frontend named as `topic_id` live. That
/// is another topic for a direct chat whose contact request was accepted.
async fn topic_of(node: &Node, topic_id: TopicId) -> Result<TopicId, String> {
    let chat = node
        .chat_id_of(StableChatId::from_frontend(topic_id))
        .await
        .map_err(|err| format!("Failed to resolve the topic: {err:?}"))?;
    Ok(chat.into())
}

#[tauri::command]
pub async fn get_log(
    topic_id: TopicId,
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
        let reference = references.remove(&op.hash);
        let simplified = simplify(
            Some(&node),
            named_topic_id,
            op.hash,
            op.header,
            op.body,
            reference,
        )
        .map_err(|err| format!("{err:?}"))?;
        let simplified = naming_chats_stably(&node, simplified)
            .await
            .map_err(|err| format!("{err:?}"))?;
        simplified_log.push(simplified);
    }

    Ok(simplified_log)
}

/// What was written into a direct chat before its contact request was
/// accepted, read as operations of the chat: the logs they sit in belong to
/// an inbox, so `get_log` does not serve them. A deleted one has no body.
#[tauri::command]
pub async fn get_preaccept_ops(
    chat_id: StableChatId,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<Vec<SimplifiedOperation>, String> {
    let node = app_node_manager.get().await?;
    let named_chat_id = chat_id;
    let chat_id = node
        .chat_id_of(chat_id)
        .await
        .map_err(|err| format!("{err:?}"))?;
    let ops = node
        .preaccept_chat_ops(chat_id)
        .await
        .map_err(|e| format!("Failed to get preaccept operations: {e:?}"))?;

    let mut simplified_ops = Vec::with_capacity(ops.len());
    for (header, payload) in ops {
        let hash = header.hash();
        let reference = node
            .recorded_op_reference(chat_id.into(), hash)
            .await
            .map_err(|err| format!("{err:?}"))?;
        let body = payload
            .map(|payload| serde_json::to_value(Payload::Chat(payload)))
            .transpose()
            .map_err(|err| format!("{err:?}"))?;
        simplified_ops.push(SimplifiedOperation {
            hash,
            header: SimplifiedHeader::from_header(named_chat_id.to_frontend(), header),
            body,
            reference,
            undecryptable: false,
        });
    }

    Ok(simplified_ops)
}

#[tauri::command]
pub async fn get_authors(
    topic_id: TopicId,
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

    /// Our device group names a direct chat by its space. The frontend
    /// knows the chat by the id it had before there was a space, so that is
    /// what it reads in the contact marker and in a read marker.
    #[tokio::test(flavor = "multi_thread")]
    async fn device_group_operations_name_a_direct_chat_as_the_frontend_knows_it() {
        use dashchat_node::testing::{TestMailbox, TestNode};
        use dashchat_node::NodeConfig;

        let mailbox = TestMailbox::from_env();
        let alice = TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), "alice")
            .await
            .add_mailbox(&mailbox)
            .await;
        let bob = TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), "bob")
            .await
            .add_mailbox(&mailbox)
            .await;
        alice
            .behavior()
            .initiate_and_establish_contact(&bob)
            .await
            .unwrap();
        let space = alice
            .direct_chat_id(bob.device_id())
            .await
            .unwrap()
            .unwrap();
        let stable = alice.stable_chat_id(space.into()).await.unwrap();
        assert_ne!(stable.to_frontend(), space.into());
        alice.mark_messages_read(space, vec![]).await.unwrap();

        let topic: TopicId = alice.device_group_topic().into();
        let log_id = dashchat_node::topic::application_log_id(topic);
        let author = alice.device_id();
        let log = alice.op_store.get_log(&author, &log_id, None).await;
        let mut named = std::collections::BTreeMap::new();
        for op in log.unwrap() {
            let operation = simplify(Some(&alice), topic, op.hash, op.header, op.body, None);
            let operation = naming_chats_stably(&alice, operation.unwrap()).await;
            let payload = operation.unwrap().body.unwrap()["payload"].clone();
            let kind = payload["type"].as_str().unwrap().to_string();
            named.insert(kind, payload["payload"].clone());
        }

        let stable = serde_json::json!(stable);
        assert_eq!(named["AddContact"]["direct_chat_topic_id"], stable);
        assert_eq!(named["ReadMessages"]["chat_id"], stable);
    }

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

        let simplified = SimplifiedHeader::from_header(topic, header);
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

        let json = serde_json::to_value(SimplifiedHeader::from_header(topic, header)).unwrap();

        assert_eq!(json["previous"], serde_json::json!([]));
        assert!(json.get("auth").is_none());
    }
}
