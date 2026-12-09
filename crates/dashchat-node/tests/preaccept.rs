use dashchat_node::topic::{application_log_id, preaccept_log_path};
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
                .map(|message| message.content.message)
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
                .any(|(_, payload)| matches!(payload, ChatPayload::EditMessage { .. }))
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
/// request arrived, under the placeholder id of their own request. Both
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

    PollConfig::seconds(20)
        .wait_for(|| async {
            let alice_knows = alice.is_accepted_contact(bobbi.device_id()).await.unwrap();
            let bobbi_knows = bobbi.is_accepted_contact(alice.device_id()).await.unwrap();
            (alice_knows && bobbi_knows)
                .then_some(())
                .ok_or("the crossed requests have not made them contacts yet")
        })
        .await
        .unwrap();
    let space = alice.direct_chat_with(&bobbi).await;
    for node in [&alice, &bobbi] {
        wait_for_messages(node, space, &["from alice", "from bobbi"]).await;
    }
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
