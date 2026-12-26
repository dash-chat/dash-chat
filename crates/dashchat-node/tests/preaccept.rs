use dashchat_node::stores::TombstoneReason;
use dashchat_node::topic::{application_log_id, contact_requests_log_id, preaccept_log_path};
use dashchat_node::{testing::*, *};
use mailbox_client::backends::mem::MemMailbox;
use p2panda::operation::{Header, LogId};

type Mailbox = MemMailbox<mailbox::MailboxOperation>;

// Mailbox-only nodes: what is under test is which log an operation travels
// in, not the transport.
async fn node(mailbox: &Mailbox, name: &str) -> TestNode {
    TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), name)
        .await
        .add_mailbox_client(mailbox.client())
        .await
}

async fn request_contact(requester: &TestNode, owner: &TestNode) -> ChatId {
    let qr = owner.create_add_contact_qr_code().await.unwrap();
    let AddContactResult::NewRequest(chat) = requester.add_contact(qr).await.unwrap() else {
        panic!("the scan must send a request");
    };
    chat
}

async fn wait_for_messages(node: &TestNode, chat: ChatId, expected: &[&str]) {
    PollConfig::seconds(20)
        .wait_for(|| async {
            let mut texts: Vec<String> = node
                .get_messages(chat)
                .await
                .unwrap()
                .into_iter()
                .map(|message| message.content.message().to_string())
                .collect();
            texts.sort();
            let mut expected: Vec<String> = expected.iter().map(|text| text.to_string()).collect();
            expected.sort();
            (texts == expected)
                .then_some(())
                .ok_or(format!("holds {texts:?}, expected {expected:?}"))
        })
        .await
        .unwrap();
}

fn log_id(header: &Header) -> LogId {
    header.extensions.log_id()
}

/// The code owner has not accepted, so the chat has no space yet. What the
/// requester writes reaches them all the same, through the requester's
/// preaccept log on their inbox.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_reaches_the_owner_before_they_accept() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;

    let header = bobbi
        .send_message_raw(chat, "before accepting".into())
        .await
        .unwrap();

    assert_ne!(log_id(&header), application_log_id(chat.into()));
    wait_for_messages(&bobbi, chat, &["before accepting"]).await;
    wait_for_messages(&alice, chat, &["before accepting"]).await;
    assert!(alice.get_contacts().await.unwrap().is_empty());
    assert_eq!(
        alice.direct_chat_id(bobbi.device_id()).await.unwrap(),
        Some(chat)
    );
}

/// Once the owner accepts, both are in the space the owner created. What
/// was written before stays readable to both there, and what follows is
/// written into the space, even when it is still addressed to the
/// placeholder id of the request.
#[tokio::test(flavor = "multi_thread")]
async fn messages_from_before_accepting_stay_once_the_space_is_shared() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    bobbi
        .send_message_raw(chat, "before accepting".into())
        .await
        .unwrap();
    wait_for_messages(&alice, chat, &["before accepting"]).await;

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    PollConfig::seconds(20)
        .wait_for(|| async {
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
    assert_ne!(space, chat);
    let header = bobbi
        .send_message_raw(chat, "after accepting".into())
        .await
        .unwrap();

    assert_eq!(log_id(&header), application_log_id(space.into()));
    for node in [&alice, &bobbi] {
        wait_for_messages(node, space, &["before accepting", "after accepting"]).await;
    }
}

/// Edits and deletes work on a message that only exists in a preaccept log,
/// and reach the owner the same way.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_can_be_edited_and_deleted_before_accepting() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    let message = bobbi.send_message_raw(chat, "frist".into()).await.unwrap();

    let edit = bobbi
        .edit_message(chat, message.hash(), "first")
        .await
        .unwrap();
    PollConfig::seconds(20)
        .wait_for(|| async {
            let ops = alice.preaccept_chat_ops(chat).await.unwrap();
            ops.iter()
                .any(|(_, op)| {
                    matches!(
                        op.as_ref().map(|op| &op.payload),
                        Some(ChatPayload::EditMessage { .. })
                    )
                })
                .then_some(())
                .ok_or(format!("alice holds {} ops, none an edit", ops.len()))
        })
        .await
        .unwrap();

    bobbi
        .delete_message_for_everyone(chat, edit.hash())
        .await
        .unwrap();
    wait_for_messages(&alice, chat, &[]).await;
}

/// Each scanned the other's code and wrote to the other before the other's
/// request arrived. Both
/// messages end up in the one chat the two requests lead to.
#[tokio::test(flavor = "multi_thread")]
async fn crossed_requests_deliver_both_sides_messages() {
    let mailbox = Mailbox::new();
    let config = NodeConfig::testing().no_p2p().no_blob_sync();
    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config, "bobbi").await;
    let alice_chat = request_contact(&alice, &bobbi).await;
    let bobbi_chat = request_contact(&bobbi, &alice).await;
    alice
        .send_message_raw(alice_chat, "from alice".into())
        .await
        .unwrap();
    bobbi
        .send_message_raw(bobbi_chat, "from bobbi".into())
        .await
        .unwrap();

    alice.add_mailbox_client(mailbox.client()).await;
    bobbi.add_mailbox_client(mailbox.client()).await;

    let space = wait_for_accepted_chat(&alice, &bobbi).await;
    for node in [&alice, &bobbi] {
        wait_for_messages(node, space, &["from alice", "from bobbi"]).await;
        wait_for_replayed(node, space).await;
    }
}

/// Nothing of the chat is read from a preaccept log any more.
async fn wait_for_replayed(node: &TestNode, chat: ChatId) {
    PollConfig::seconds(20)
        .wait_for(|| async {
            let ops = node.preaccept_chat_ops(chat).await.unwrap();
            let left = ops.iter().filter(|(_, op)| op.is_some()).count();
            (left == 0).then_some(()).ok_or(format!(
                "{left} operations are still read from preaccept logs"
            ))
        })
        .await
        .unwrap();
}

async fn space_log(node: &TestNode, chat: ChatId, author: &TestNode) -> Vec<Header> {
    let log_id = application_log_id(chat.into());
    let author = author.device_id();
    let log = node.op_store.get_log(&author, &log_id, None).await;
    log.unwrap().into_iter().map(|op| op.header).collect()
}

/// Once accepted, the requester publishes what they wrote before into the
/// space, dated as first written, so each message shows once on both sides
/// and under the same reference as before.
#[tokio::test(flavor = "multi_thread")]
async fn messages_from_before_accepting_are_replayed_into_the_space() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    let first = bobbi.send_message_raw(chat, "first".into()).await.unwrap();
    let second = bobbi.send_message_raw(chat, "second".into()).await.unwrap();
    wait_for_messages(&alice, chat, &["first", "second"]).await;
    let reference = alice.op_reference(chat, first.hash()).await.unwrap();

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    let space = wait_for_accepted_chat(&alice, &bobbi).await;

    for node in [&alice, &bobbi] {
        wait_for_replayed(node, space).await;
        wait_for_messages(node, space, &["first", "second"]).await;
        let replayed = space_log(node, space, &bobbi).await;
        let written: Vec<u64> = [&first, &second]
            .iter()
            .map(|header| header.extensions.timestamp().into())
            .collect();
        let dated: Vec<u64> = replayed
            .iter()
            .map(|header| header.extensions.timestamp().into())
            .filter(|timestamp| written.contains(timestamp))
            .collect();
        assert_eq!(dated, written);
        let copy = replayed
            .iter()
            .find(|header| u64::from(header.extensions.timestamp()) == written[0])
            .unwrap();
        assert_ne!(copy.hash(), first.hash());
        assert_eq!(
            node.op_reference(space, copy.hash()).await.unwrap(),
            reference
        );
    }
}

/// The frontend is served operations that are stored but not processed yet,
/// with a reference computed from what the store holds. That must be the one
/// processing records, both for a preaccept message and for its copy.
#[tokio::test(flavor = "multi_thread")]
async fn a_reference_computed_from_the_store_is_the_recorded_one() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    let first = bobbi.send_message_raw(chat, "first".into()).await.unwrap();
    wait_for_messages(&alice, chat, &["first"]).await;
    let recorded = alice.op_reference(chat, first.hash()).await.unwrap();

    let (header, op) = alice
        .preaccept_chat_ops(chat)
        .await
        .unwrap()
        .into_iter()
        .find(|(header, _)| header.hash() == first.hash())
        .unwrap();
    assert_eq!(
        OpReference::of_op(&header, &op.unwrap().plaintext),
        recorded
    );

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    let space = wait_for_accepted_chat(&alice, &bobbi).await;
    wait_for_replayed(&alice, space).await;
    let log = alice
        .op_store
        .get_log(&bobbi.device_id(), &application_log_id(space.into()), None)
        .await
        .unwrap();
    let copy = log
        .iter()
        .find(|op| op.header.extensions.timestamp() == first.extensions.timestamp())
        .unwrap();
    let body = copy.body.as_ref().unwrap().as_ref().unwrap();
    assert_eq!(OpReference::of_op(&copy.header, &body.to_bytes()), recorded);
}

/// An edit made before accepting is replayed after the message it edits, and
/// the message can be edited on from its copy in the space.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_from_before_accepting_is_replayed_with_its_message() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    let message = bobbi.send_message_raw(chat, "frist".into()).await.unwrap();
    let edit = bobbi
        .edit_message(chat, message.hash(), "first")
        .await
        .unwrap();
    wait_for_messages(&alice, chat, &["frist"]).await;

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    let space = wait_for_accepted_chat(&alice, &bobbi).await;

    for node in [&alice, &bobbi] {
        wait_for_replayed(node, space).await;
        wait_for_messages(node, space, &["frist"]).await;
    }
    let replayed = space_log(&bobbi, space, &bobbi).await;
    let edit_copy = replayed
        .iter()
        .find(|header| header.extensions.timestamp() == edit.extensions.timestamp())
        .unwrap();
    bobbi
        .edit_message(space, edit_copy.hash(), "first!")
        .await
        .unwrap();
}

/// A preaccept log is one per sender, apart from the contact request.
#[tokio::test(flavor = "multi_thread")]
async fn a_preaccept_message_sits_in_its_own_log_of_the_inbox() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let qr = alice.create_add_contact_qr_code().await.unwrap();
    let inbox = alice
        .get_active_inbox_topics()
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .topic;
    let AddContactResult::NewRequest(chat) = bobbi.add_contact(qr).await.unwrap() else {
        panic!("the scan must send a request");
    };

    let header = bobbi.send_message_raw(chat, "hello".into()).await.unwrap();

    let path = preaccept_log_path(bobbi.device_id());
    assert_eq!(
        log_id(&header),
        LogId::from_topic_and_path(inbox.into(), &path)
    );
    assert_eq!(header.seq_num, 0);
}

/// Waits until both hold a space for their direct chat, and returns it once
/// it is the same one on both sides.
async fn wait_for_accepted_chat(alice: &TestNode, bobbi: &TestNode) -> ChatId {
    let mut spaces = vec![];
    for (node, peer) in [(alice, bobbi), (bobbi, alice)] {
        PollConfig::seconds(20)
            .wait_for(|| async {
                let accepted = node.accepted_direct_chat(peer.device_id()).await.unwrap();
                accepted.map(|_| ()).ok_or("the chat has no space yet")
            })
            .await
            .unwrap();
        spaces.extend(node.accepted_direct_chat(peer.device_id()).await.unwrap());
    }
    assert_eq!(spaces[0], spaces[1]);
    spaces[0]
}

/// There is no space while the request waits. Once the owner accepts, both
/// sides hold the space the owner created as the one of their direct chat.
#[tokio::test(flavor = "multi_thread")]
async fn accepting_moves_both_sides_to_the_owners_space() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    wait_for_messages(&alice, chat, &[]).await;
    bobbi.send_message_raw(chat, "hello".into()).await.unwrap();
    wait_for_messages(&alice, chat, &["hello"]).await;
    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        let accepted = node.accepted_direct_chat(peer.device_id()).await.unwrap();
        assert_eq!(accepted, None);
    }

    alice.behavior().accept_next_contact().await.unwrap();

    assert_ne!(wait_for_accepted_chat(&alice, &bobbi).await, chat);
}

/// Checks that each of `alice` and `bobbi` names the chat at `chat` by the
/// other's device, and that this name leads back to `chat`.
async fn assert_named_by_peer(alice: &TestNode, bobbi: &TestNode, chat: ChatId) {
    for (node, peer) in [(alice, bobbi), (bobbi, alice)] {
        let named = ChatRef::Direct(peer.device_id());
        assert_eq!(node.chat_ref(chat.into()).await.unwrap(), named);
        assert_eq!(node.chat_id_of(named).await.unwrap(), chat);
    }
}

/// A direct chat is named by its peer when the request is made, when the
/// acceptance is reduced and once both are contacts. Only where that name
/// leads changes: to the space, once there is one.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_is_named_by_its_peer_through_its_acceptance() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    wait_for_messages(&alice, chat, &[]).await;
    wait_for_request_from(&alice, &bobbi).await;
    assert_named_by_peer(&alice, &bobbi, chat).await;

    alice.behavior().accept_next_contact().await.unwrap();
    let space = wait_for_accepted_chat(&alice, &bobbi).await;

    assert_named_by_peer(&alice, &bobbi, space).await;
    assert_contacts_through_one_accept(&alice, &bobbi).await;
    assert_named_by_peer(&alice, &bobbi, space).await;
}

/// Two requests that cross lead to one chat, which each side names by the
/// other's device from its own request on.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_is_named_by_its_peer_through_crossed_requests() {
    let mailbox = Mailbox::new();
    let config = NodeConfig::testing().no_p2p().no_blob_sync();
    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config, "bobbi").await;
    let chat = request_contact(&alice, &bobbi).await;
    assert_eq!(request_contact(&bobbi, &alice).await, chat);
    assert_named_by_peer(&alice, &bobbi, chat).await;

    alice.add_mailbox_client(mailbox.client()).await;
    bobbi.add_mailbox_client(mailbox.client()).await;
    let space = wait_for_accepted_chat(&alice, &bobbi).await;

    assert_named_by_peer(&alice, &bobbi, space).await;
    assert_contacts_through_one_accept(&alice, &bobbi).await;
    assert_named_by_peer(&alice, &bobbi, space).await;
}

/// Neither taps accept. One of the two answers the other's request with a
/// `ContactRequestAccept` on its own, and both end up in the one space that
/// it creates.
#[tokio::test(flavor = "multi_thread")]
async fn crossed_requests_settle_both_sides_on_the_same_space() {
    let mailbox = Mailbox::new();
    let config = NodeConfig::testing().no_p2p().no_blob_sync();
    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config, "bobbi").await;
    let alice_chat = request_contact(&alice, &bobbi).await;
    let bobbi_chat = request_contact(&bobbi, &alice).await;

    alice.add_mailbox_client(mailbox.client()).await;
    bobbi.add_mailbox_client(mailbox.client()).await;

    let chat = wait_for_accepted_chat(&alice, &bobbi).await;
    assert!(![alice_chat, bobbi_chat].contains(&chat));
    assert_contacts_through_one_accept(&alice, &bobbi).await;
}

/// Both become contacts of each other, through the one
/// `ContactRequestAccept` that one of them published.
async fn assert_contacts_through_one_accept(alice: &TestNode, bobbi: &TestNode) {
    let mut accepts = 0;
    for (node, peer) in [(alice, bobbi), (bobbi, alice)] {
        PollConfig::seconds(20)
            .wait_for(|| async {
                let contacts = node.get_contacts().await.unwrap();
                contacts
                    .contains(&peer.agent_id())
                    .then_some(())
                    .ok_or("the other never became a contact")
            })
            .await
            .unwrap();
        for reply in peer.local_store.get_reply_inbox_topics().await.unwrap() {
            let log_id = contact_requests_log_id(reply.topic.into());
            let author = node.device_id();
            let log = node.op_store.get_log(&author, &log_id, None).await;
            accepts += log.unwrap().len();
        }
    }
    assert_eq!(accepts, 1, "only one of the two answers the other");
}

async fn wait_for_request_from(node: &TestNode, requester: &TestNode) {
    PollConfig::seconds(20)
        .wait_for(|| async {
            let known = node.lookup_contact(requester.device_id()).await.unwrap();
            known.map(|_| ()).ok_or("the request never arrived")
        })
        .await
        .unwrap();
}

/// Alice has Bobbi's request and scans his code instead of tapping accept:
/// the two requests cross all the same, and one of the two answers.
#[tokio::test(flavor = "multi_thread")]
async fn scanning_someone_who_requested_us_accepts_them() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let bobbi_chat = request_contact(&bobbi, &alice).await;
    wait_for_request_from(&alice, &bobbi).await;

    let alice_chat = request_contact(&alice, &bobbi).await;

    let chat = wait_for_accepted_chat(&alice, &bobbi).await;
    assert!(![alice_chat, bobbi_chat].contains(&chat));
    assert_contacts_through_one_accept(&alice, &bobbi).await;
}

/// When two requests cross, the one of the two who does not answer can not
/// accept by hand either: accepting creates the space, and the other one
/// is to create it.
#[tokio::test(flavor = "multi_thread")]
async fn a_crossed_request_is_only_accepted_by_the_one_who_answers() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let (answerer, other) = if alice.device_id() < bobbi.device_id() {
        (alice, bobbi)
    } else {
        (bobbi, alice)
    };
    let answerer_qr = answerer.create_add_contact_qr_code().await.unwrap();
    let answerer_agent = answerer.agent_id();
    let answerer_device = answerer.device_id();
    request_contact(&answerer, &other).await;
    wait_for_request_from(&other, &answerer).await;
    answerer.shutdown().await;

    other.add_contact(answerer_qr).await.unwrap();

    assert!(other.accept_contact(answerer_agent).await.is_err());
    let space = other.accepted_direct_chat(answerer_device).await.unwrap();
    assert_eq!(space, None);
}

/// Bobbi's request expired before Alice wrote hers, so the two did not
/// cross: hers replaces his, and is the only one left to accept.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_written_after_the_others_expired_replaces_it() {
    let mailbox = Mailbox::new();
    let mut config = NodeConfig::testing().no_p2p().no_blob_sync();
    config.contact_code_expiry = chrono::Duration::seconds(1);
    let alice = TestNode::new(config.clone(), "alice")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new(config, "bobbi")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    request_contact(&bobbi, &alice).await;
    wait_for_request_from(&alice, &bobbi).await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let alice_chat = request_contact(&alice, &bobbi).await;
    wait_for_request_from(&bobbi, &alice).await;

    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        let accepted = node.accepted_direct_chat(peer.device_id()).await.unwrap();
        assert_eq!(accepted, None);
    }
    alice.accept_contact(bobbi.agent_id()).await.unwrap_err();

    bobbi.accept_contact(alice.agent_id()).await.unwrap();

    let space = wait_for_accepted_chat(&alice, &bobbi).await;
    assert_ne!(space, alice_chat);
    for (node, peer) in [(&alice, &bobbi), (&bobbi, &alice)] {
        let chat = node.direct_chat_id(peer.device_id()).await.unwrap();
        assert_eq!(chat, Some(space));
    }
    bobbi
        .send_message_raw(alice_chat, "hello".into())
        .await
        .unwrap();
    wait_for_messages(&alice, space, &["hello"]).await;
}

/// Someone whose request is not accepted can only write what a person writes
/// in a chat. Anything else in their preaccept log is ignored, like an
/// introduction of agents, which would otherwise mark the chat as a group.
#[tokio::test(flavor = "multi_thread")]
async fn a_preaccept_log_only_carries_what_a_person_writes() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    let agents = [(bobbi.device_id(), alice.agent_id())].into();
    bobbi
        .publish_chat_raw(chat, ChatPayload::IntroduceAgents { agents })
        .await
        .unwrap();
    bobbi.send_message_raw(chat, "hello".into()).await.unwrap();

    wait_for_messages(&alice, chat, &["hello"]).await;
    assert_eq!(
        alice.lookup_contact(bobbi.device_id()).await.unwrap(),
        Some(bobbi.agent_id())
    );
    assert!(
        !alice
            .projection
            .get_group_chat_ids()
            .await
            .unwrap()
            .contains(&chat)
    );
}

/// What the deletes `author` published into the space target, as the
/// frontend reads them from the log.
async fn space_delete_targets(
    node: &TestNode,
    chat: ChatId,
    author: &TestNode,
) -> Vec<OpReference> {
    let log_id = application_log_id(chat.into());
    let log = node
        .op_store
        .get_log(&author.device_id(), &log_id, None)
        .await
        .unwrap();
    let mut found = Vec::new();
    for op in log {
        let Ok(Some(body)) = op.body else { continue };
        if let Ok(Payload::Chat(ChatPayload::DeleteMessage { targets })) =
            Payload::try_from_body(&body)
        {
            found.extend(targets);
        }
    }
    found
}

async fn wait_for_space_copy(node: &TestNode, chat: ChatId, author: &TestNode, of: &Header) {
    PollConfig::seconds(20)
        .wait_for(|| async {
            let log = space_log(node, chat, author).await;
            log.iter()
                .any(|header| header.extensions.timestamp() == of.extensions.timestamp())
                .then_some(())
                .ok_or("the space does not hold the copy yet")
        })
        .await
        .unwrap();
}

/// A message deleted for ourselves while it only sat in a preaccept log
/// stays deleted when its author publishes it into the space.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_deleted_for_me_stays_deleted_when_replayed() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    let message = bobbi.send_message_raw(chat, "oops".into()).await.unwrap();
    bobbi.send_message_raw(chat, "kept".into()).await.unwrap();
    wait_for_messages(&alice, chat, &["oops", "kept"]).await;
    alice
        .delete_message_for_me(chat, message.hash())
        .await
        .unwrap();
    wait_for_messages(&alice, chat, &["kept"]).await;

    let space = alice.accept_contact(bobbi.agent_id()).await.unwrap();

    wait_for_space_copy(&alice, space, &bobbi, &message).await;
    wait_for_replayed(&alice, space).await;
    wait_for_messages(&alice, space, &["kept"]).await;
    wait_for_messages(&bobbi, space, &["oops", "kept"]).await;
}

/// A message deleted for everyone before accepting keeps its place in the
/// chat: the operation is still served, without a payload, on both sides
/// and after accepting too, as it can not be published into the space.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_deleted_before_accepting_keeps_its_place() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    let message = bobbi.send_message_raw(chat, "oops".into()).await.unwrap();
    wait_for_messages(&alice, chat, &["oops"]).await;
    let delete = bobbi
        .delete_message_for_everyone(chat, message.hash())
        .await
        .unwrap();
    wait_for_messages(&alice, chat, &[]).await;

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    let space = wait_for_accepted_chat(&alice, &bobbi).await;

    // The frontend must be told about the copy of the delete in the space,
    // because the copy in the preaccept log is no longer served once the
    // space holds one.
    let delete_hash = delete.hash();
    alice
        .watcher
        .lock()
        .await
        .watch_mapped(std::time::Duration::from_secs(20), |n: &Notification| {
            let op = n.op()?;
            let is_delete = matches!(
                op.payload,
                Some(Payload::Chat(ChatPayload::DeleteMessage { .. }))
            );
            (is_delete && op.header.hash() != delete_hash).then_some(())
        })
        .await
        .expect("the delete published into the space is announced");

    for node in [&alice, &bobbi] {
        wait_for_space_copy(node, space, &bobbi, &delete).await;
        wait_for_replayed(node, space).await;
        let ops = node.preaccept_chat_ops(space).await.unwrap();
        let deleted: Vec<_> = ops.iter().map(|(header, _)| header.hash()).collect();
        assert_eq!(deleted, vec![message.hash()]);
        let tombstones = node.chat_tombstones(space).await.unwrap();
        assert_eq!(
            tombstones.get(&message.hash()),
            Some(&TombstoneReason::DeletedForEveryone)
        );
        let reference = node.op_reference(space, message.hash()).await.unwrap();
        let targets = space_delete_targets(node, space, &bobbi).await;
        assert_eq!(targets, vec![reference]);
    }
}

/// The owner's own accept and the acceptance it is reduced as both finish
/// the exchange; the contact is recorded once.
#[tokio::test(flavor = "multi_thread")]
async fn accepting_records_the_contact_once() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    request_contact(&bobbi, &alice).await;
    wait_for_request_from(&alice, &bobbi).await;

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    wait_for_accepted_chat(&bobbi, &alice).await;
    PollConfig::seconds(20)
        .wait_for(|| async {
            let contact = bobbi.is_accepted_contact(alice.device_id()).await.unwrap();
            contact.then_some(()).ok_or("bobbi has no contact yet")
        })
        .await
        .unwrap();

    for node in [&alice, &bobbi] {
        let log_id = LogId::from(node.device_group_topic());
        let me = node.device_id();
        let log = node.op_store.get_log(&me, &log_id, None).await;
        let markers = log
            .unwrap()
            .into_iter()
            .filter_map(|op| op.body.ok().flatten())
            .filter(|body| {
                matches!(
                    Payload::try_from_body(body),
                    Ok(Payload::DeviceGroup(DeviceGroupPayload::AddContact { .. }))
                )
            })
            .count();
        assert_eq!(markers, 1);
    }
}

/// A caller that has not followed the chat to its space yet still addresses
/// the placeholder id, also in a write that names a message.
#[tokio::test(flavor = "multi_thread")]
async fn a_preaccept_message_can_be_acted_on_under_the_placeholder_id_after_accepting() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    let kept = bobbi.send_message_raw(chat, "kept".into()).await.unwrap();
    let gone = bobbi.send_message_raw(chat, "gone".into()).await.unwrap();
    wait_for_messages(&alice, chat, &["kept", "gone"]).await;

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    let space = wait_for_accepted_chat(&alice, &bobbi).await;
    assert_ne!(space, chat);
    PollConfig::seconds(20)
        .wait_for(|| async {
            let joined = bobbi.is_accepted_contact(alice.device_id()).await.unwrap();
            joined
                .then_some(())
                .ok_or("bobbi has not joined the space yet")
        })
        .await
        .unwrap();

    bobbi
        .add_reaction(chat, kept.hash(), Some("👍".into()))
        .await
        .unwrap();
    bobbi
        .delete_message_for_me(chat, gone.hash())
        .await
        .unwrap();
    PollConfig::seconds(20)
        .wait_for(|| async {
            let tombstones = bobbi.chat_tombstones(chat).await.unwrap();
            tombstones
                .values()
                .any(|reason| *reason == TombstoneReason::DeletedForMe)
                .then_some(())
                .ok_or("the delete for me has not been processed yet")
        })
        .await
        .unwrap();
}

/// A delete for me names the chat by its peer. Processed after the chat
/// settled, it finds its message in the space.
#[tokio::test(flavor = "multi_thread")]
async fn a_delete_for_me_applies_after_accepting() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    let first = bobbi.send_message_raw(chat, "first".into()).await.unwrap();
    wait_for_messages(&alice, chat, &["first"]).await;
    let message = bobbi.op_reference(chat, first.hash()).await.unwrap();

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    let space = wait_for_accepted_chat(&alice, &bobbi).await;
    wait_for_replayed(&bobbi, space).await;

    bobbi
        .publish_device_group_raw(DeviceGroupPayload::DeleteForMe(DeleteForMePayload {
            chat: ChatRef::Direct(alice.device_id()),
            message,
        }))
        .await
        .unwrap();
    PollConfig::seconds(20)
        .wait_for(|| async {
            let tombstones = bobbi.chat_tombstones(space).await.unwrap();
            (tombstones.len() >= 2)
                .then_some(())
                .ok_or(format!("tombstoned in the space: {tombstones:?}"))
        })
        .await
        .unwrap();
    wait_for_messages(&bobbi, space, &[]).await;
}

/// The requester has processed the acceptance but may not have joined the
/// space yet. What they write then is not lost: it goes into the space, or
/// into their preaccept log and from there into the space.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_as_the_acceptance_arrives_is_delivered() {
    let mailbox = Mailbox::new();
    let alice = node(&mailbox, "alice").await;
    let bobbi = node(&mailbox, "bobbi").await;
    let chat = request_contact(&bobbi, &alice).await;
    bobbi.send_message_raw(chat, "before".into()).await.unwrap();
    wait_for_messages(&alice, chat, &["before"]).await;

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    let alice_id = alice.device_id();
    // Polled tightly, to write before the join that follows has finished.
    let space = loop {
        if let Some(space) = bobbi.accepted_direct_chat(alice_id).await.unwrap() {
            break space;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    };
    bobbi.send_message_raw(chat, "during".into()).await.unwrap();

    for node in [&alice, &bobbi] {
        wait_for_replayed(node, space).await;
        wait_for_messages(node, space, &["before", "during"]).await;
    }
}
