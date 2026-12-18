//! The messages projection holds what reducing the chat's logs gives.

#![cfg(test)]

use dashchat_node::{mailbox::MailboxOperation, testing::*, *};
use mailbox_client::backends::mem::MemMailbox;

async fn make_node(mailbox: &MemMailbox<MailboxOperation>, name: &str) -> TestNode {
    TestNode::new(NodeConfig::testing(), name)
        .await
        .add_mailbox_client(mailbox.client())
        .await
}

/// What the logs of `chat_id` hold, in the projection's shape and order.
async fn messages_from_logs(
    node: &TestNode,
    chat_id: ChatId,
) -> Vec<(DeviceId, u64, Option<String>)> {
    let mut messages: Vec<_> = node
        .get_messages(chat_id)
        .await
        .unwrap()
        .into_iter()
        .map(|m| {
            (
                m.content.lamport,
                u64::from(m.timestamp),
                m.author,
                m.content.message.into_inner(),
            )
        })
        .collect();
    messages.sort();
    messages
        .into_iter()
        .map(|(_, timestamp, author, text)| (author, timestamp, Some(text)))
        .collect()
}

async fn projected(node: &TestNode, peer: &TestNode) -> Vec<(DeviceId, u64, Option<String>)> {
    node.messages(ChatRef::Direct(peer.device_id()))
        .await
        .unwrap()
        .into_iter()
        .map(|m| {
            (
                m.author,
                m.timestamp,
                m.content.map(|c| c.message.into_inner()),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_chat_messages_match_the_logs() {
    dashchat_node::testing::setup_tracing(&["dashchat=info"], true);
    let poll = PollConfig::default();
    let mailbox = MemMailbox::new();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    let chat_id = alice.direct_chat_with(&bobbi).await;

    alice.send_message_raw(chat_id, "one".into()).await.unwrap();
    bobbi.send_message_raw(chat_id, "two".into()).await.unwrap();
    alice
        .send_message_raw(chat_id, "three".into())
        .await
        .unwrap();

    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        poll.wait_for(|| async {
            let n = projected(node, peer).await.len();
            (n == 3).then_some(()).ok_or(n)
        })
        .await
        .unwrap();
        assert_eq!(
            projected(node, peer).await,
            messages_from_logs(node, chat_id).await
        );
    }
    let texts: Vec<_> = projected(&alice, &bobbi)
        .await
        .into_iter()
        .map(|(_, _, text)| text)
        .collect();
    assert_eq!(texts, ["one", "two", "three"].map(|t| Some(t.to_string())));
}

async fn texts(node: &TestNode, peer: &TestNode) -> Vec<Option<String>> {
    projected(node, peer)
        .await
        .into_iter()
        .map(|(_, _, text)| text)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn deletes_reach_the_projection() {
    dashchat_node::testing::setup_tracing(&["dashchat=info"], true);
    let poll = PollConfig::default();
    let mailbox = MemMailbox::new();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    let chat_id = alice.direct_chat_with(&bobbi).await;

    let one = alice.send_message_raw(chat_id, "one".into()).await.unwrap();
    let two = alice.send_message_raw(chat_id, "two".into()).await.unwrap();
    poll.wait_for(|| async {
        let n = texts(&bobbi, &alice).await.len();
        (n == 2).then_some(()).ok_or(n)
    })
    .await
    .unwrap();

    let uno = alice
        .edit_message(chat_id, one.hash(), "uno")
        .await
        .unwrap();
    poll.wait_for(|| async {
        let edits = edit_texts(&bobbi, &alice).await;
        (edits[0] == ["uno"]).then_some(()).ok_or(edits)
    })
    .await
    .unwrap();

    alice
        .delete_message_for_everyone(chat_id, uno.hash())
        .await
        .unwrap();
    let deleted = vec![None, Some("two".to_string())];
    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        poll.wait_for(|| async {
            let texts = texts(node, peer).await;
            (texts == deleted).then_some(()).ok_or(texts)
        })
        .await
        .unwrap();
        assert!(edit_texts(node, peer).await.concat().is_empty());
    }

    bobbi
        .delete_message_for_me(chat_id, two.hash())
        .await
        .unwrap();
    poll.wait_for(|| async {
        let texts = texts(&bobbi, &alice).await;
        (texts == [None]).then_some(()).ok_or(texts)
    })
    .await
    .unwrap();
    assert_eq!(texts(&alice, &bobbi).await, deleted);
}

async fn reactions(node: &TestNode, peer: &TestNode) -> Vec<Vec<(AgentId, String)>> {
    node.messages(ChatRef::Direct(peer.device_id()))
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.reactions.into_iter().collect())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn reactions_reach_the_projection() {
    dashchat_node::testing::setup_tracing(&["dashchat=info"], true);
    let poll = PollConfig::default();
    let mailbox = MemMailbox::new();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    let chat_id = alice.direct_chat_with(&bobbi).await;

    let one = alice.send_message_raw(chat_id, "one".into()).await.unwrap();
    poll.wait_for(|| async {
        let n = texts(&bobbi, &alice).await.len();
        (n == 1).then_some(()).ok_or(n)
    })
    .await
    .unwrap();

    bobbi
        .add_reaction(chat_id, one.hash(), Some("👍".into()))
        .await
        .unwrap();
    bobbi
        .add_reaction(chat_id, one.hash(), Some("🎉".into()))
        .await
        .unwrap();
    let replaced = vec![vec![(bobbi.agent_id(), "🎉".to_string())]];
    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        poll.wait_for(|| async {
            let reactions = reactions(node, peer).await;
            (reactions == replaced).then_some(()).ok_or(reactions)
        })
        .await
        .unwrap();
    }

    bobbi.add_reaction(chat_id, one.hash(), None).await.unwrap();
    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        poll.wait_for(|| async {
            let reactions = reactions(node, peer).await;
            (reactions == [vec![]]).then_some(()).ok_or(reactions)
        })
        .await
        .unwrap();
    }
}

async fn edit_texts(node: &TestNode, peer: &TestNode) -> Vec<Vec<String>> {
    node.messages(ChatRef::Direct(peer.device_id()))
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.edits.into_iter().map(|edit| edit.text).collect())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn only_valid_edits_reach_the_projection() {
    dashchat_node::testing::setup_tracing(&["dashchat=info"], true);
    let poll = PollConfig::default();
    let mailbox = MemMailbox::new();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    let chat_id = alice.direct_chat_with(&bobbi).await;

    let original = alice
        .send_message_raw(chat_id, "Helo".into())
        .await
        .unwrap();
    poll.wait_for(|| async {
        let n = texts(&bobbi, &alice).await.len();
        (n == 1).then_some(()).ok_or(n)
    })
    .await
    .unwrap();
    let reference = alice.op_reference(chat_id, original.hash()).await.unwrap();

    let first = alice
        .edit_message(chat_id, original.hash(), "Hello")
        .await
        .unwrap();
    // The author's own check reads the logs, which can lag a publish.
    poll.wait_for(|| async {
        let edits = edit_texts(&alice, &bobbi).await;
        (edits == [["Hello"]]).then_some(()).ok_or(edits)
    })
    .await
    .unwrap();
    alice
        .edit_message(chat_id, first.hash(), "Hello!")
        .await
        .unwrap();
    // Not the author.
    bobbi
        .edit_message_raw(chat_id, reference.clone(), "hijacked")
        .await
        .unwrap();
    // A second edit of a target that is edited already.
    alice
        .edit_message_raw(chat_id, reference, "Hullo")
        .await
        .unwrap();

    let chain = vec![vec!["Hello".to_string(), "Hello!".to_string()]];
    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        poll.wait_for(|| async {
            let edits = edit_texts(node, peer).await;
            (edits == chain).then_some(()).ok_or(edits)
        })
        .await
        .unwrap();
    }
}
