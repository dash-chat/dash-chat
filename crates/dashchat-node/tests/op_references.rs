//! Stable operation references: every processed operation with a payload is
//! recorded under a digest all peers agree on, for chat (encrypted) topics.

#![cfg(test)]

use std::collections::BTreeSet;

use dashchat_node::{mailbox::MailboxOperation, testing::*, *};
use mailbox_client::backends::mem::MemMailbox;

async fn make_node(mailbox: &MemMailbox<MailboxOperation>, name: &str) -> TestNode {
    TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), name)
        .await
        .add_mailbox_client(mailbox.client())
        .await
}

async fn reference(node: &TestNode, chat_id: ChatId, hash: p2panda::Hash) -> Option<OpReference> {
    node.projection
        .op_reference(chat_id.into(), hash, HashFnId::ContentV1)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn author_and_recipient_record_the_same_reference() {
    dashchat_node::testing::setup_tracing(&["dashchat=info"], true);
    let poll = PollConfig {
        poll_timeout: std::time::Duration::from_secs(30),
        ..PollConfig::default()
    };
    let mailbox = MemMailbox::new();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    let chat_id = alice.direct_chat_with(&bobbi);

    let header = alice
        .send_message(chat_id, "hello", None, None)
        .await
        .unwrap();
    let hash = header.hash();

    let log_id = alice.app_message_log_id(chat_id.into()).await.unwrap();
    let log = alice
        .op_store
        .get_log(&alice.device_id(), &log_id, None)
        .await
        .unwrap();
    let published = log
        .into_iter()
        .find(|op| op.hash == hash)
        .and_then(|op| op.body.unwrap())
        .expect("the message has a payload");
    let payload = Payload::try_from_body(&published).unwrap();
    // Recipients hash their own encoding of the payload, so it has to match
    // the bytes the author published.
    assert_eq!(payload.as_bytes().unwrap(), published.to_bytes());
    let expected = OpReference::content_v1(
        alice.device_id(),
        header.extensions.timestamp().into(),
        &payload,
    )
    .unwrap();

    assert_eq!(
        reference(&alice, chat_id, hash).await,
        Some(expected.clone())
    );

    poll.wait_for(|| async {
        let found = reference(&bobbi, chat_id, hash).await;
        (found.as_ref() == Some(&expected))
            .then_some(())
            .ok_or(found)
    })
    .await
    .unwrap();

    for node in [&alice, &bobbi] {
        assert_eq!(
            node.projection
                .resolve_op_reference(chat_id.into(), &expected)
                .await
                .unwrap(),
            BTreeSet::from([hash]),
        );
    }
}
