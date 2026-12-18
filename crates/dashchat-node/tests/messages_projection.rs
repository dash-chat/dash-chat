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

    // Not the author.
    bobbi
        .edit_message_raw(chat_id, reference.clone(), "hijacked")
        .await
        .unwrap();
    let first = alice
        .edit_message(chat_id, original.hash(), "Hello")
        .await
        .unwrap();
    alice
        .edit_message(chat_id, first.hash(), "Hello!")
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

async fn chat_texts(node: &TestNode, chat: ChatRef) -> Vec<String> {
    node.messages(chat)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|m| m.content.map(|c| c.message.into_inner()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn group_chat_messages_reach_every_member() {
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

    let chat_id = alice
        .create_chat_group(maplit::btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::manage(),
        })
        .await
        .unwrap();
    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();
    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    alice.send_message_raw(chat_id, "one".into()).await.unwrap();
    poll.wait_for(|| async {
        let texts = chat_texts(&bobbi, ChatRef::Group(chat_id)).await;
        (texts == ["one"]).then_some(()).ok_or(texts)
    })
    .await
    .unwrap();
    bobbi.send_message_raw(chat_id, "two".into()).await.unwrap();

    for node in [&alice, &bobbi] {
        poll.wait_for(|| async {
            let texts = chat_texts(node, ChatRef::Group(chat_id)).await;
            (texts == ["one", "two"]).then_some(()).ok_or(texts)
        })
        .await
        .unwrap();
        // The group's messages are not filed under the direct chat.
        assert_eq!(
            texts(
                node,
                if node.device_id() == alice.device_id() {
                    &bobbi
                } else {
                    &alice
                }
            )
            .await,
            []
        );
    }
}

/// A message written before the contact request is accepted is one message
/// before and after it is published again into the chat's space.
#[tokio::test(flavor = "multi_thread")]
async fn a_preaccept_message_stays_one_message() {
    dashchat_node::testing::setup_tracing(&["dashchat=info"], true);
    let poll = PollConfig::seconds(20);
    let mailbox = MemMailbox::new();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    let AddContactResult::NewRequest(chat) = bobbi.add_contact(qr).await.unwrap() else {
        panic!("the scan must send a request");
    };
    bobbi
        .send_message_raw(chat, "before accepting".into())
        .await
        .unwrap();
    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        poll.wait_for(|| async {
            let texts = chat_texts(node, ChatRef::Direct(peer.device_id())).await;
            (texts == ["before accepting"]).then_some(()).ok_or(texts)
        })
        .await
        .unwrap();
    }

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    poll.wait_for(|| async {
        bobbi
            .is_accepted_contact(alice.device_id())
            .await
            .unwrap()
            .then_some(())
            .ok_or("bobbi has not processed the acceptance yet")
    })
    .await
    .unwrap();
    let space = alice.direct_chat_with(&bobbi).await;
    bobbi
        .send_message_raw(chat, "after accepting".into())
        .await
        .unwrap();

    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        poll.wait_for(|| async {
            let texts = chat_texts(node, ChatRef::Direct(peer.device_id())).await;
            (texts == ["before accepting", "after accepting"])
                .then_some(())
                .ok_or(texts)
        })
        .await
        .unwrap();
    }
    // The replay into the space has happened: the logs hold the message there.
    poll.wait_for(|| async {
        let n = alice.get_messages(space).await.unwrap().len();
        (n >= 2).then_some(()).ok_or(n)
    })
    .await
    .unwrap();
    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        assert_eq!(
            chat_texts(node, ChatRef::Direct(peer.device_id())).await,
            ["before accepting", "after accepting"]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn delivery_and_read_state_reach_the_projection() {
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
    let at_alice = ChatRef::Direct(bobbi.device_id());
    let at_bobbi = ChatRef::Direct(alice.device_id());

    let one = alice.send_message_raw(chat_id, "one".into()).await.unwrap();
    let two = alice.send_message_raw(chat_id, "two".into()).await.unwrap();

    poll.wait_for(|| async {
        let n = bobbi.unread_count(at_bobbi).await.unwrap();
        (n == 2).then_some(()).ok_or(n)
    })
    .await
    .unwrap();
    assert_eq!(alice.unread_count(at_alice).await.unwrap(), 0);

    poll.wait_for(|| async {
        let delivered: Vec<_> = alice
            .messages(at_alice)
            .await
            .unwrap()
            .into_iter()
            .map(|m| m.delivered)
            .collect();
        (delivered == [true, true]).then_some(()).ok_or(delivered)
    })
    .await
    .unwrap();

    let places: Vec<_> = alice
        .messages(at_alice)
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.place.map(|place| (place.log.author, place.seq_num)))
        .collect();
    assert_eq!(
        places,
        [
            Some((alice.device_id(), one.seq_num)),
            Some((alice.device_id(), two.seq_num)),
        ]
    );

    bobbi
        .mark_messages_read(chat_id, vec![one.hash()])
        .await
        .unwrap();
    poll.wait_for(|| async {
        let n = bobbi.unread_count(at_bobbi).await.unwrap();
        (n == 1).then_some(()).ok_or(n)
    })
    .await
    .unwrap();
    let read: Vec<_> = bobbi
        .messages(at_bobbi)
        .await
        .unwrap()
        .into_iter()
        .map(|m| (m.hash, m.read))
        .collect();
    assert_eq!(read, [(one.hash(), true), (two.hash(), false)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscriber_hears_of_each_change() {
    dashchat_node::testing::setup_tracing(&["dashchat=info"], true);
    let mailbox = MemMailbox::new();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    let chat_id = alice.direct_chat_with(&bobbi).await;
    let at_bobbi = ChatRef::Direct(alice.device_id());

    let mut changes = bobbi.subscribe_messages(at_bobbi);
    changes.mark_unchanged();
    alice.send_message_raw(chat_id, "one".into()).await.unwrap();

    let wait = std::time::Duration::from_secs(10);
    while bobbi.messages(at_bobbi).await.unwrap().is_empty() {
        tokio::time::timeout(wait, changes.changed())
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(texts(&bobbi, &alice).await, [Some("one".to_string())]);
}
