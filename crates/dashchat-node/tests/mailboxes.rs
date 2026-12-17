use std::time::Duration;

use dashchat_node::{mailbox::MailboxOperation, testing::*, *};
use mailbox_client::backends::toy::ToyMailboxClient;

#[tokio::test(flavor = "multi_thread")]
async fn mailbox_late_join() {
    dashchat_node::testing::setup_tracing(
        &[
            "dashchat=info",
            "mailbox_server=info",
            "p2panda_stream=warn",
            "p2panda_auth=warn",
            "p2panda_spaces=warn",
            "aliased=warn",
        ],
        true,
    );

    let mailbox = TestMailbox::from_env();
    let poll = PollConfig::default();
    let config = NodeConfig::testing();

    // Start with no mailbox
    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config.clone(), "bobbi").await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();

    alice.add_mailbox(&mailbox).await;
    bobbi.add_mailbox(&mailbox).await;

    alice.behavior().accept_next_contact().await.unwrap();

    // NOTE: the standard "behavior" can't work here because we're explicitly
    // testing adding the mailbox late, which means the accept_next_contact part
    // will timeout until a mailbox is added. So that's why we don't do the following
    // in this special case test:
    //
    // alice
    //     .behavior()
    //     .initiate_and_establish_contact(&bobbi)
    //     .await
    //     .unwrap();

    let chat = alice.direct_chat_with(&bobbi).await;
    alice.send_message_raw(chat, "Hello".into()).await.unwrap();

    // Introduce delay to let the first message be stored and force missing synchronization with the second one

    alice.send_message_raw(chat, "Hello2".into()).await.unwrap();

    println!("=== adding mailboxes ===");

    println!("=== added mailboxes ===");

    poll.wait_for(|| async {
        (alice.get_messages(chat).await.unwrap().len() == 2
            && bobbi.get_messages(chat).await.unwrap().len() == 2)
            .then_some(())
            .ok_or("message not received")
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn test_mailbox_restart_relay() {
    dashchat_node::testing::setup_tracing(
        &[
            "dashchat=info",
            "mailbox_server=info",
            "p2panda_stream=warn",
            "p2panda_auth=warn",
            "p2panda_spaces=warn",
            "aliased=warn",
        ],
        true,
    );

    let poll = PollConfig::default();
    let mut config = NodeConfig::testing();
    config.mailboxes_config.active_interval = Duration::from_millis(1000);
    config.mailboxes_config.between_polls_delay = Duration::from_millis(100);

    // Start a test mailbox server
    let (server, _temp_file) = mailbox_server::test_utils::create_test_server().await;
    let url = server.server_address().unwrap().to_string();
    let url = url.trim_end_matches('/').to_string();

    // === Phase 1: Setup — establish contact and exchange messages ===

    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config.clone(), "bobbi").await;

    let alice_agent_id = alice.agent_id();
    let bobbi_agent_id = bobbi.agent_id();

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();

    let dummy_key = || iroh::SecretKey::generate().public();
    alice
        .add_mailbox_client(ToyMailboxClient::<MailboxOperation>::new(
            "mailbox-1".into(),
            &url,
            dummy_key(),
            std::sync::Arc::new(mailbox_client::NoopUnfetchedBlobTracker),
            alice.mailboxes.upload_tracker(),
            alice.http_client(),
        ))
        .await;
    bobbi
        .add_mailbox_client(ToyMailboxClient::<MailboxOperation>::new(
            "mailbox-1".into(),
            &url,
            dummy_key(),
            std::sync::Arc::new(mailbox_client::NoopUnfetchedBlobTracker),
            bobbi.mailboxes.upload_tracker(),
            bobbi.http_client(),
        ))
        .await;

    alice.behavior().accept_next_contact().await.unwrap();

    let chat = alice.direct_chat_with(&bobbi).await;

    alice
        .send_message_raw(chat, "Hello 1".into())
        .await
        .unwrap();
    alice
        .send_message_raw(chat, "Hello 2".into())
        .await
        .unwrap();

    poll.wait_for(|| async {
        (bobbi.get_messages(chat).await.unwrap().len() == 2)
            .then_some(())
            .ok_or("bobbi hasn't received both messages yet")
    })
    .await
    .unwrap();

    // === Phase 2: Restart both nodes at the same paths ===

    let alice_dir = alice.shutdown().await;
    let bobbi_dir = bobbi.shutdown().await;

    let alice = TestNode::new_at_path(config.clone(), "alice", alice_dir).await;
    let bobbi = TestNode::new_at_path(config.clone(), "bobbi", bobbi_dir).await;

    // Verify agent IDs are preserved across restart
    assert_eq!(alice.agent_id(), alice_agent_id);
    assert_eq!(bobbi.agent_id(), bobbi_agent_id);

    // Add fresh mailbox clients
    alice
        .add_mailbox_client(ToyMailboxClient::<MailboxOperation>::new(
            "mailbox-1".into(),
            &url,
            dummy_key(),
            std::sync::Arc::new(mailbox_client::NoopUnfetchedBlobTracker),
            alice.mailboxes.upload_tracker(),
            alice.http_client(),
        ))
        .await;
    bobbi
        .add_mailbox_client(ToyMailboxClient::<MailboxOperation>::new(
            "mailbox-1".into(),
            &url,
            dummy_key(),
            std::sync::Arc::new(mailbox_client::NoopUnfetchedBlobTracker),
            bobbi.mailboxes.upload_tracker(),
            bobbi.http_client(),
        ))
        .await;

    // === Phase 3: Post-restart — send more messages and verify all are received ===

    let chat = alice.direct_chat_with(&bobbi).await;

    alice
        .send_message_raw(chat, "Hello 3".into())
        .await
        .unwrap();
    alice
        .send_message_raw(chat, "Hello 4".into())
        .await
        .unwrap();

    poll.wait_for(|| async {
        let msgs = bobbi.get_messages(chat).await.unwrap();
        (msgs.len() == 4).then_some(()).ok_or(format!(
            "expected 4 messages, got {} ({:?})",
            msgs.len(),
            msgs
        ))
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "this test is only really meaningful when we have groups"]
async fn test_multiple_mailboxes_group_pivot() {
    dashchat_node::testing::setup_tracing(
        &[
            "dashchat=info",
            "p2panda_stream=warn",
            "p2panda_auth=warn",
            "p2panda_spaces=warn",
            "aliased=warn",
        ],
        true,
    );

    let mb1 = TestMailbox::from_env();
    let mb2 = TestMailbox::from_env();
    let alice = TestNode::new(NodeConfig::testing(), "alice")
        .await
        .add_mailbox(&mb1)
        .await;

    let bobbi = TestNode::new(NodeConfig::testing(), "bobbi")
        .await
        .add_mailbox(&mb1)
        .await
        .add_mailbox(&mb2)
        .await;

    let carol = TestNode::new(NodeConfig::testing(), "carol")
        .await
        .add_mailbox(&mb2)
        .await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    carol
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    todo!("this test is only really meaningful when we have groups");
}

#[tokio::test(flavor = "multi_thread")]
async fn own_operations_reach_the_mailbox_without_waiting_for_a_poll() {
    dashchat_node::testing::setup_tracing(
        &[
            "dashchat=info",
            "mailbox_server=info",
            "p2panda_stream=warn",
            "p2panda_auth=warn",
            "p2panda_spaces=warn",
            "aliased=warn",
        ],
        true,
    );

    let mut config = NodeConfig::testing();
    config.mailboxes_config.active_interval = Duration::from_secs(60);

    let mailbox = TestMailbox::from_env();
    let alice = TestNode::new(config, "alice").await;
    let chat = alice
        .create_chat_group(std::collections::BTreeMap::new())
        .await
        .unwrap();

    alice.add_mailbox(&mailbox).await;
    let mailbox_id = alice
        .mailboxes
        .active_mailbox_ids()
        .borrow()
        .iter()
        .next()
        .cloned()
        .unwrap();
    let tracked = alice.mailboxes.tracked_mailbox(&mailbox_id).await.unwrap();
    PollConfig::default()
        .wait_for(|| async {
            tracked
                .health()
                .borrow()
                .last_success_at
                .is_some()
                .then_some(())
                .ok_or("registration poll hasn't completed")
        })
        .await
        .unwrap();

    let alice_log = Log::new(
        alice.device_id(),
        dashchat_node::topic::application_log_id(*chat),
    );
    let synced_before_send = alice
        .mailboxes
        .operation_tracker()
        .get_synced(&mailbox_id, &chat, &alice_log)
        .await
        .unwrap();

    alice.send_message_raw(chat, "Hello".into()).await.unwrap();

    PollConfig::seconds(5)
        .wait_for(|| async {
            let synced = alice
                .mailboxes
                .operation_tracker()
                .get_synced(&mailbox_id, &chat, &alice_log)
                .await
                .unwrap();
            (synced > synced_before_send)
                .then_some(())
                .ok_or(format!("mailbox still at {synced:?}"))
        })
        .await
        .unwrap();
}
