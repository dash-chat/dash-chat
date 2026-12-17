use std::collections::BTreeMap;
use std::time::Duration;

use dashchat_node::testing::{PollConfig, TestMailbox, TestNode};
use dashchat_node::{ChatId, ChatRef, NodeConfig, Notification, OpReference};
use p2panda::Hash;

use super::delivery_markers::{self, DeliveryMarkers};
use super::events::{of_operation, MessageEvent};
use super::read_markers::{self, ReadMarker};
use super::timeline::EntryId;
use super::{read, Chat};
use crate::node::FrontendTopic;

async fn lone_group() -> (TestNode, ChatId) {
    let alice = TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), "alice").await;
    let chat_id = alice.create_chat_group(BTreeMap::new()).await.unwrap();
    (alice, chat_id)
}

async fn two_friends() -> (TestNode, TestNode, ChatId) {
    let mailbox = TestMailbox::from_env();
    let alice = TestNode::new(NodeConfig::testing(), "alice")
        .await
        .add_mailbox(&mailbox)
        .await;
    let bobbi = TestNode::new(NodeConfig::testing(), "bobbi")
        .await
        .add_mailbox(&mailbox)
        .await;
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    let chat_id = alice.direct_chat_with(&bobbi).await;
    (alice, bobbi, chat_id)
}

async fn chat(node: &TestNode, chat_id: ChatId) -> Chat {
    let named = FrontendTopic::of(node, chat_id.into()).await.unwrap();
    read(node, named).await.unwrap()
}

async fn send(node: &TestNode, chat_id: ChatId, text: &str) -> Hash {
    node.send_message(chat_id, text, None, None)
        .await
        .unwrap()
        .hash()
}

/// The id of the message the operation `hash` created, once it is processed.
async fn message_id(node: &TestNode, chat_id: ChatId, hash: Hash) -> OpReference {
    PollConfig::default()
        .wait_for(|| async { node.op_reference(chat_id, hash).await.map(|_| ()) })
        .await
        .unwrap();
    node.op_reference(chat_id, hash).await.unwrap()
}

/// The JSON the frontend is served for `message`, once it is as `expected`
/// says.
async fn served_message(
    node: &TestNode,
    chat_id: ChatId,
    message: &OpReference,
    expected: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let serve = || async {
        let chat = chat(node, chat_id).await;
        let served = chat
            .conversation
            .message(message)
            .map(|placed| &placed.message);
        serde_json::to_value(served).unwrap()
    };
    PollConfig::default()
        .wait_for(|| async {
            let served = serve().await;
            expected(&served).then_some(()).ok_or(served)
        })
        .await
        .unwrap();
    serve().await
}

/// What the frontend is told the operation `hash` changed, once the node
/// notifies of it.
async fn event_of(node: &TestNode, hash: Hash) -> Option<MessageEvent> {
    let operation = node
        .watcher
        .lock()
        .await
        .watch_mapped(Duration::from_secs(30), |n: &Notification| {
            n.op()
                .filter(|op| op.header.hash() == hash && op.payload.is_some())
                .cloned()
        })
        .await
        .expect("the operation is notified");
    of_operation(node, &operation).await.unwrap()
}

async fn delivery_once(
    node: &TestNode,
    chat_id: ChatId,
    reached: impl Fn(&DeliveryMarkers) -> bool,
) -> DeliveryMarkers {
    let read_delivery = || async {
        let chat = chat(node, chat_id).await;
        delivery_markers::of(node, chat_id, &chat.conversation, node.device_id())
            .await
            .unwrap()
    };
    PollConfig::default()
        .wait_for(|| async {
            let delivery = read_delivery().await;
            reached(&delivery).then_some(()).ok_or(delivery)
        })
        .await
        .unwrap();
    read_delivery().await
}

#[tokio::test(flavor = "multi_thread")]
async fn pages_tile_the_timeline_from_the_newest_entry() {
    let (alice, chat_id) = lone_group().await;
    let mut sent = Vec::new();
    for text in ["one", "two", "three", "four", "five"] {
        let hash = send(&alice, chat_id, text).await;
        sent.push(EntryId::Message(message_id(&alice, chat_id, hash).await));
    }

    let timeline = chat(&alice, chat_id).await.timeline;
    let mut pages = Vec::new();
    let mut to = None;
    loop {
        let page = timeline.page(None, to.as_ref(), 2);
        to = page.from.clone();
        pages.push(page);
        if to.is_none() {
            break;
        }
    }

    assert_eq!(pages[0].to, None);
    assert_eq!(pages[1].to, pages[0].from);
    let mut oldest_first: Vec<EntryId> = pages
        .iter()
        .rev()
        .flat_map(|page| page.entries.iter().map(|entry| entry.id.clone()))
        .collect();
    let group_creation = oldest_first.remove(0);
    assert!(matches!(group_creation, EntryId::Other(_)));
    assert_eq!(oldest_first, sent);

    let settled = &pages[1];
    assert_eq!(
        &timeline.page(settled.from.as_ref(), settled.to.as_ref(), 2),
        settled
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_is_served_as_it_is_now_and_its_versions_as_they_were() {
    let (alice, chat_id) = lone_group().await;
    let message_hash = send(&alice, chat_id, "helo").await;
    let message = message_id(&alice, chat_id, message_hash).await;
    let reply_hash = alice
        .send_message(chat_id, "what?", None, Some(message_hash))
        .await
        .unwrap()
        .hash();
    let reply = message_id(&alice, chat_id, reply_hash).await;

    let edit_hash = alice
        .edit_message(chat_id, message_hash, "hello")
        .await
        .unwrap()
        .hash();
    let edit = message_id(&alice, chat_id, edit_hash).await;
    alice
        .add_reaction(chat_id, message_hash, Some("👍".into()))
        .await
        .unwrap();

    let served = served_message(&alice, chat_id, &message, |served| {
        served["status"] == "edited" && served["reactions"] != serde_json::json!({})
    })
    .await;
    assert_eq!(served["text"], "hello");
    assert_eq!(served["version"], serde_json::to_value(&edit).unwrap());
    assert_eq!(served["reactions"][alice.agent_id().to_string()], "👍");

    let served_reply = served_message(&alice, chat_id, &reply, |served| !served.is_null()).await;
    assert_eq!(served_reply["status"], "sent");
    assert_eq!(
        served_reply["replyTo"],
        serde_json::json!({ "message": message, "version": message, "deletedForMe": false })
    );
    let conversation = chat(&alice, chat_id).await.conversation;
    assert_eq!(conversation.version(&message).unwrap().text, "helo");
    assert_eq!(conversation.version(&edit).unwrap().text, "hello");

    alice
        .delete_message_for_everyone(chat_id, edit_hash)
        .await
        .unwrap();
    let deleted = served_message(&alice, chat_id, &message, |served| {
        served["status"] == "deletedForEveryone"
    })
    .await;
    assert!(deleted.get("text").is_none());

    alice
        .delete_message_for_me(chat_id, reply_hash)
        .await
        .unwrap();
    served_message(&alice, chat_id, &reply, |served| served.is_null()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_says_when_what_it_replies_to_was_deleted_for_me() {
    let (alice, chat_id) = lone_group().await;
    let message_hash = send(&alice, chat_id, "first").await;
    let reply_hash = alice
        .send_message(chat_id, "second", None, Some(message_hash))
        .await
        .unwrap()
        .hash();
    let reply = message_id(&alice, chat_id, reply_hash).await;

    alice
        .delete_message_for_me(chat_id, message_hash)
        .await
        .unwrap();

    served_message(&alice, chat_id, &reply, |served| {
        served["replyTo"]["deletedForMe"] == true
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_change_to_a_message_is_told_by_its_id() {
    let (alice, chat_id) = lone_group().await;
    let named = FrontendTopic(ChatRef::Group(chat_id));

    let message_hash = send(&alice, chat_id, "helo").await;
    let created = event_of(&alice, message_hash).await;
    let message = message_id(&alice, chat_id, message_hash).await;
    let timeline = chat(&alice, chat_id).await.timeline;
    let entry = timeline
        .entry_of(&EntryId::Message(message.clone()))
        .cloned()
        .unwrap();
    assert_eq!(
        created,
        Some(MessageEvent::Created {
            chat_id: named,
            entry
        })
    );

    let edit = alice
        .edit_message(chat_id, message_hash, "hello")
        .await
        .unwrap()
        .hash();
    assert_eq!(
        event_of(&alice, edit).await,
        Some(MessageEvent::Edited {
            chat_id: named,
            id: message.clone()
        })
    );

    let reaction = alice
        .add_reaction(chat_id, message_hash, Some("👍".into()))
        .await
        .unwrap()
        .hash();
    assert_eq!(
        event_of(&alice, reaction).await,
        Some(MessageEvent::Reacted {
            chat_id: named,
            id: message.clone(),
            agent: alice.agent_id(),
            emoji: Some("👍".into()),
        })
    );

    let delete = alice
        .delete_message_for_me(chat_id, edit)
        .await
        .unwrap()
        .hash();
    assert_eq!(
        event_of(&alice, delete).await,
        Some(MessageEvent::DeletedForMe {
            chat_id: named,
            id: message
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_chat_shows_our_blocking_of_the_peer_and_is_searched_by_text() {
    let (alice, bobbi, chat_id) = two_friends().await;
    let hash = send(&alice, chat_id, "See you at Noon").await;
    let message = message_id(&alice, chat_id, hash).await;

    alice.block_contact(bobbi.agent_id()).await.unwrap();
    let shows_the_block = || async {
        let chat = chat(&alice, chat_id).await;
        let page = chat.timeline.page(None, None, 20);
        page.entries
            .iter()
            .any(|entry| matches!(entry.id, EntryId::Other(_)))
            .then_some(chat)
            .ok_or(page)
    };
    PollConfig::default()
        .wait_for(|| async { shows_the_block().await.map(|_| ()) })
        .await
        .unwrap();

    let chat = shows_the_block().await.unwrap();
    let found = chat.timeline.search(&chat.conversation, "noon");
    assert_eq!(found, [message]);
    assert!(chat
        .timeline
        .search(&chat.conversation, "midnight")
        .is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_reaches_a_hub_and_then_the_peer() {
    let (alice, _bobbi, chat_id) = two_friends().await;
    let hash = send(&alice, chat_id, "hello").await;
    let message = message_id(&alice, chat_id, hash).await;

    let delivery = delivery_once(&alice, chat_id, |delivery| {
        delivery.hub.is_some() && delivery.delivered.is_some()
    })
    .await;

    assert_eq!(delivery.hub, Some(message.clone()));
    assert_eq!(delivery.delivered, Some(message));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_message_nearest_to_a_time_is_found_among_all_of_them() {
    let (alice, chat_id) = lone_group().await;
    let first_hash = send(&alice, chat_id, "first").await;
    let first = message_id(&alice, chat_id, first_hash).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let last_hash = send(&alice, chat_id, "last").await;
    let last = message_id(&alice, chat_id, last_hash).await;

    let conversation = chat(&alice, chat_id).await.conversation;

    assert_eq!(conversation.message_nearest_to(0), Some(&first));
    assert_eq!(conversation.message_nearest_to(u64::MAX), Some(&last));
}

#[tokio::test(flavor = "multi_thread")]
async fn reading_a_message_reads_every_message_before_it() {
    let (alice, bobbi, chat_id) = two_friends().await;
    let first_hash = send(&bobbi, chat_id, "one").await;
    let first = message_id(&bobbi, chat_id, first_hash).await;
    let second_hash = send(&bobbi, chat_id, "two").await;
    let second = message_id(&bobbi, chat_id, second_hash).await;
    let me = alice.device_id();
    let markers = || async {
        let chat = chat(&alice, chat_id).await;
        read_markers::of(&chat.timeline, &chat.conversation, &chat.read, me)
    };

    PollConfig::default()
        .wait_for(|| async {
            let chat = chat(&alice, chat_id).await;
            chat.conversation.message(&second).map(|_| ()).ok_or(())
        })
        .await
        .unwrap();
    assert_eq!(markers().await, []);

    let chat = chat(&alice, chat_id).await;
    let newly_read = read_markers::read_along_with(
        &chat.timeline,
        &chat.conversation,
        &chat.read,
        me,
        std::slice::from_ref(&second),
    );
    let read_ids: Vec<_> = newly_read
        .iter()
        .map(|placed| placed.message.id.clone())
        .collect();
    assert_eq!(read_ids, [first, second.clone()]);
    alice
        .mark_messages_read(
            chat_id,
            newly_read.iter().map(|placed| placed.hash).collect(),
        )
        .await
        .unwrap();

    let read_up_to_second = vec![ReadMarker {
        author: bobbi.device_id(),
        up_to: second,
    }];
    PollConfig::default()
        .wait_for(|| async {
            let markers = markers().await;
            (markers == read_up_to_second).then_some(()).ok_or(markers)
        })
        .await
        .unwrap();
}
