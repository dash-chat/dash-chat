use dashchat_node::topic::application_log_id;
use dashchat_node::{testing::*, *};

const TRACING_FILTER: [&str; 5] = [
    "inbox=info",
    "dashchat=info",
    "p2panda_stream=info",
    "p2panda_auth=warn",
    "p2panda_spaces=info",
];

#[tokio::test(flavor = "multi_thread")]
async fn test_inbox_2() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let mailbox = TestMailbox::from_env();
    let alice = TestNode::new(NodeConfig::testing(), "alice")
        .await
        .add_mailbox(&mailbox)
        .await;
    let bobbi = TestNode::new(NodeConfig::testing(), "bobbi")
        .await
        .add_mailbox(&mailbox)
        .await;

    println!("nodes:");
    println!("alice: {}", alice.device_id());
    println!("bobbi: {}", bobbi.device_id());

    introduce_peers([&alice, &bobbi]).await.unwrap();

    println!("peers see each other");

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    assert_eq!(alice.get_contacts().await.unwrap(), vec![bobbi.agent_id()]);
    assert_eq!(bobbi.get_contacts().await.unwrap(), vec![alice.agent_id()]);

    let direct_chat_topic = alice.direct_chat_with(&bobbi).await;

    tracing::info!(topic = ?direct_chat_topic.aliased(), "direct chat id");

    alice
        .send_message_raw(direct_chat_topic, "Hello".into())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn test_p2p_inbox_2() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let config = NodeConfig::testing();
    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config, "bobbi").await;

    introduce_peers([&alice, &bobbi]).await.unwrap();

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    assert_eq!(alice.get_contacts().await.unwrap(), vec![bobbi.agent_id()]);
    assert_eq!(bobbi.get_contacts().await.unwrap(), vec![alice.agent_id()]);

    let direct_chat_topic = alice.direct_chat_with(&bobbi).await;

    tracing::info!(topic = ?direct_chat_topic.aliased(), "direct chat id");

    alice
        .send_message_raw(direct_chat_topic, "Hello".into())
        .await
        .unwrap();
}

/// Bobbi scans Alice's code while they can't reach each other and restarts
/// before they ever sync. When they meet again Alice must still get the
/// request, or she never learns Bobbi exists.
#[tokio::test(flavor = "multi_thread")]
async fn test_p2p_request_survives_requester_restart() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let config = NodeConfig::testing().random_network_id();
    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config.clone(), "bobbi").await;
    let bobbi_device_id = bobbi.device_id();

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();

    let bobbi_dir = bobbi.shutdown().await;
    let bobbi = TestNode::new_at_path(config, "bobbi", bobbi_dir).await;
    introduce_peers([&alice, &bobbi]).await.unwrap();

    PollConfig::seconds(20)
        .wait_for(|| async {
            match alice.lookup_contact(bobbi_device_id).await.unwrap() {
                Some(_) => Ok(()),
                None => Err("alice never received bobbi's contact request"),
            }
        })
        .await
        .unwrap();

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    PollConfig::seconds(20)
        .wait_for(|| async {
            match bobbi
                .get_contacts()
                .await
                .unwrap()
                .contains(&alice.agent_id())
            {
                true => Ok(()),
                false => Err("bobbi never became alice's contact"),
            }
        })
        .await
        .unwrap();
    assert!(
        bobbi
            .local_store
            .get_requested_inbox_topics_with_owner()
            .await
            .unwrap()
            .is_empty()
    );
}

/// Bobbi's request expires before it ever syncs. Scanning a fresh code from
/// Alice must start a new exchange, not report the dead one as already sent.
#[tokio::test(flavor = "multi_thread")]
async fn test_expired_unsynced_request_can_be_sent_again() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let mut config = NodeConfig::testing().random_network_id();
    config.contact_code_expiry = chrono::Duration::seconds(1);
    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config.clone(), "bobbi").await;
    let bobbi_device_id = bobbi.device_id();

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    let AddContactResult::NewRequest(first_chat) = bobbi.add_contact(qr).await.unwrap() else {
        panic!("the first scan must send a request");
    };

    let bobbi_dir = bobbi.shutdown().await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let bobbi = TestNode::new_at_path(config, "bobbi", bobbi_dir).await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    let AddContactResult::NewRequest(second_chat) = bobbi.add_contact(qr).await.unwrap() else {
        panic!("a scan after the first request expired must send a new one");
    };
    assert_eq!(
        first_chat, second_chat,
        "a repeated request must name the direct chat space of the first"
    );
    introduce_peers([&alice, &bobbi]).await.unwrap();

    PollConfig::seconds(20)
        .wait_for(|| async {
            match alice.lookup_contact(bobbi_device_id).await.unwrap() {
                Some(_) => Ok(()),
                None => Err("alice never received bobbi's second contact request"),
            }
        })
        .await
        .unwrap();
}

/// Scanning the code of someone who is already a contact must not send them
/// another contact request.
#[tokio::test(flavor = "multi_thread")]
async fn test_rescanning_an_accepted_contact_sends_no_request() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let config = NodeConfig::testing().random_network_id();
    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config, "bobbi").await;
    let bobbi_device_id = bobbi.device_id();
    introduce_peers([&alice, &bobbi]).await.unwrap();

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();
    PollConfig::default()
        .wait_for(|| async {
            match alice.lookup_contact(bobbi_device_id).await.unwrap() {
                Some(_) => Ok(()),
                None => Err("alice hasn't received bobbi's request yet"),
            }
        })
        .await
        .unwrap();
    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    PollConfig::seconds(20)
        .wait_for(|| async {
            match bobbi
                .get_contacts()
                .await
                .unwrap()
                .contains(&alice.agent_id())
            {
                true => Ok(()),
                false => Err("bobbi never became alice's contact"),
            }
        })
        .await
        .unwrap();

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    assert!(matches!(
        bobbi.add_contact(qr).await.unwrap(),
        AddContactResult::AlreadyRequested(_)
    ));
}

/// Bobbi scans Alice's code with no internet, then restarts once a mailbox is
/// reachable. The two never meet directly, so the request must reach Alice
/// through the mailbox.
#[tokio::test(flavor = "multi_thread")]
async fn test_request_reaches_owner_through_mailbox_after_requester_restart() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let config = NodeConfig::testing().random_network_id();
    let mailbox = TestMailbox::from_env();
    let alice = TestNode::new(config.clone(), "alice")
        .await
        .add_mailbox(&mailbox)
        .await;
    let bobbi = TestNode::new(config.clone(), "bobbi").await;
    let bobbi_device_id = bobbi.device_id();

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();

    let bobbi_dir = bobbi.shutdown().await;
    let _bobbi = TestNode::new_at_path(config, "bobbi", bobbi_dir)
        .await
        .add_mailbox(&mailbox)
        .await;

    PollConfig::seconds(20)
        .wait_for(|| async {
            match alice.lookup_contact(bobbi_device_id).await.unwrap() {
                Some(_) => Ok(()),
                None => Err("alice never received bobbi's contact request"),
            }
        })
        .await
        .unwrap();
}

/// Bobbi's request to Alice expired unanswered. When Alice later scans Bobbi,
/// her request must not be auto-accepted as a mutual add: Bobbi's side no
/// longer counts his expired request as pending.
#[tokio::test(flavor = "multi_thread")]
async fn test_expired_request_does_not_auto_accept_the_owners_request() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let mut config = NodeConfig::testing().random_network_id();
    config.contact_code_expiry = chrono::Duration::seconds(1);
    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config.clone(), "bobbi").await;
    let alice_device_id = alice.device_id();

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();

    let bobbi_dir = bobbi.shutdown().await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let bobbi = TestNode::new_at_path(config, "bobbi", bobbi_dir).await;

    let qr = bobbi.create_add_contact_qr_code().await.unwrap();
    alice.add_contact(qr).await.unwrap();
    introduce_peers([&alice, &bobbi]).await.unwrap();

    PollConfig::seconds(20)
        .wait_for(|| async {
            match bobbi.lookup_contact(alice_device_id).await.unwrap() {
                Some(_) => Ok(()),
                None => Err("bobbi never received alice's contact request"),
            }
        })
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    assert!(
        !bobbi
            .get_contacts()
            .await
            .unwrap()
            .contains(&alice.agent_id())
    );
}

/// Bobbi scans Alice's code on a LAN without internet and leaves before Alice
/// accepts; Alice's app is then backgrounded, which on iOS rebuilds her node.
/// When they meet again Bobbi must still learn he was accepted, or Alice never
/// becomes his contact.
#[tokio::test(flavor = "multi_thread")]
async fn test_p2p_acceptance_survives_acceptor_restart() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let config = NodeConfig::testing().random_network_id();
    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config.clone(), "bobbi").await;
    let bobbi_agent_id = bobbi.agent_id();
    let bobbi_device_id = bobbi.device_id();

    introduce_peers([&alice, &bobbi]).await.unwrap();

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();
    PollConfig::seconds(20)
        .wait_for(|| async {
            match alice.lookup_contact(bobbi_device_id).await.unwrap() {
                Some(_) => Ok(()),
                None => Err("alice hasn't received bobbi's request yet"),
            }
        })
        .await
        .unwrap();

    let bobbi_dir = bobbi.shutdown().await;
    alice.accept_contact(bobbi_agent_id).await.unwrap();
    let alice_dir = alice.shutdown().await;

    let alice = TestNode::new_at_path(config.clone(), "alice", alice_dir).await;
    let bobbi = TestNode::new_at_path(config, "bobbi", bobbi_dir).await;
    introduce_peers([&alice, &bobbi]).await.unwrap();

    PollConfig::seconds(20)
        .wait_for(|| async {
            match bobbi
                .get_contacts()
                .await
                .unwrap()
                .contains(&alice.agent_id())
            {
                true => Ok(()),
                false => Err("bobbi never learned that alice accepted"),
            }
        })
        .await
        .unwrap();
}

/// How many profiles `author` published to `chat`, as `holder` has them.
async fn profiles_in(holder: &TestNode, author: DeviceId, chat: ChatId) -> usize {
    holder
        .op_store
        .get_log(&author, &application_log_id(chat.into()), None)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|op| Payload::try_from_body(&op.body.unwrap()?).ok())
        .filter(|payload| matches!(payload, Payload::Chat(ChatPayload::SetProfile(_))))
        .count()
}

/// Bobbi scans Alice's code with a mailbox as their only link, and Alice
/// answers nothing before she accepts. He must still get her key bundle, or he
/// cannot create their direct chat space ahead of her acceptance.
#[tokio::test(flavor = "multi_thread")]
async fn test_requester_gets_code_owner_keybundle_from_mailbox() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let mailbox = mailbox_client::backends::mem::MemMailbox::<mailbox::MailboxOperation>::new();
    let config = NodeConfig::testing().no_p2p().no_blob_sync();
    let alice = TestNode::new(config.clone(), "alice")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new(config, "bobbi")
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();

    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        bobbi.keybundle_of(alice.device_id()),
    )
    .await
    .expect("bobbi never received alice's key bundle")
    .unwrap();
}

/// Bobbi scans Alice's code and writes to her before she has answered. She
/// can read it while still deciding, and once she accepts they talk both ways.
#[tokio::test(flavor = "multi_thread")]
async fn test_requester_messages_before_acceptance() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let poll = PollConfig::seconds(20);
    let mailbox = mailbox_client::backends::mem::MemMailbox::<mailbox::MailboxOperation>::new();
    let config = NodeConfig::testing().no_p2p().no_blob_sync();
    let alice = TestNode::new(config.clone(), "alice")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new(config, "bobbi")
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();
    let chat = bobbi.direct_chat_with(&alice).await;

    bobbi.send_message_raw(chat, "before".into()).await.unwrap();

    poll.wait_for(|| async {
        (alice.get_messages(chat).await.unwrap().len() == 1)
            .then_some(())
            .ok_or("alice hasn't received the message sent before she accepted")
    })
    .await
    .unwrap();
    assert!(alice.get_contacts().await.unwrap().is_empty());

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    poll.wait_for(|| async {
        bobbi
            .get_contacts()
            .await
            .unwrap()
            .contains(&alice.agent_id())
            .then_some(())
            .ok_or("bobbi never learned alice accepted")
    })
    .await
    .unwrap();

    alice.send_message_raw(chat, "after".into()).await.unwrap();
    poll.consistency([&alice, &bobbi], &[chat.into()])
        .await
        .unwrap();
    assert_eq!(bobbi.get_messages(chat).await.unwrap().len(), 2);
}

/// Alice follows the space Bobbi made by requesting contact, to read what he
/// writes ahead of her answer. Rejecting him ends that.
#[tokio::test(flavor = "multi_thread")]
async fn test_rejecting_a_request_leaves_the_requesters_space() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let poll = PollConfig::seconds(20);
    let mailbox = mailbox_client::backends::mem::MemMailbox::<mailbox::MailboxOperation>::new();
    let alice = TestNode::new(mailbox_only_config(), "alice")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new(mailbox_only_config(), "bobbi")
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();
    let chat = bobbi.direct_chat_with(&alice).await;

    poll.wait_for(|| async {
        let followed = alice.local_store.subscribed_spaces().await.unwrap();
        followed
            .contains(&chat.into())
            .then_some(())
            .ok_or("alice has not joined bobbi's space yet")
    })
    .await
    .unwrap();

    alice
        .reject_contact_request(bobbi.agent_id())
        .await
        .unwrap();
    let followed = alice.local_store.subscribed_spaces().await.unwrap();
    assert!(!followed.contains(&chat.into()));
}

/// Blocking Bobbi while his request is pending stops Alice following the
/// space he made. Unblocking him undoes that: she reads what he writes next.
#[tokio::test(flavor = "multi_thread")]
async fn test_unblocking_a_requester_follows_their_space_again() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let poll = PollConfig::seconds(20);
    let mailbox = mailbox_client::backends::mem::MemMailbox::<mailbox::MailboxOperation>::new();
    let alice = TestNode::new(mailbox_only_config(), "alice")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new(mailbox_only_config(), "bobbi")
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    bobbi.add_contact(qr).await.unwrap();
    let chat = bobbi.direct_chat_with(&alice).await;
    let follows = || async {
        let followed = alice.local_store.subscribed_spaces().await.unwrap();
        followed.contains(&chat.into())
    };

    poll.wait_for(|| async {
        follows()
            .await
            .then_some(())
            .ok_or("alice has not joined bobbi's space yet")
    })
    .await
    .unwrap();

    alice.block_contact(bobbi.agent_id()).await.unwrap();
    assert!(!follows().await);

    alice.unblock_contact(bobbi.agent_id()).await.unwrap();
    assert!(follows().await);

    bobbi.send_message_raw(chat, "after".into()).await.unwrap();
    poll.wait_for(|| async {
        (alice.get_messages(chat).await.unwrap().len() == 1)
            .then_some(())
            .ok_or("alice has not received what bobbi wrote after she unblocked him")
    })
    .await
    .unwrap();
}

fn mailbox_only_config() -> NodeConfig {
    NodeConfig::testing().no_p2p().no_blob_sync()
}

/// The requester generates the space of a direct chat and names it in the
/// request: both sides use that one, and every pair gets its own.
#[tokio::test(flavor = "multi_thread")]
async fn test_direct_chat_takes_place_in_the_requesters_space() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let poll = PollConfig::seconds(20);
    let mailbox = mailbox_client::backends::mem::MemMailbox::<mailbox::MailboxOperation>::new();
    let alice = TestNode::new(mailbox_only_config(), "alice")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new(mailbox_only_config(), "bobbi")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let carol = TestNode::new(mailbox_only_config(), "carol")
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    let AddContactResult::NewRequest(bobbi_chat) = bobbi.add_contact(qr.clone()).await.unwrap()
    else {
        panic!("bobbi's scan must send a request");
    };
    let AddContactResult::NewRequest(carol_chat) = carol.add_contact(qr).await.unwrap() else {
        panic!("carol's scan must send a request");
    };
    assert_ne!(bobbi_chat, carol_chat);

    for (requester, chat) in [(&bobbi, bobbi_chat), (&carol, carol_chat)] {
        poll.wait_for(|| async {
            match alice.direct_chat_id(requester.device_id()).await.unwrap() {
                Some(known) if known == chat => Ok(()),
                other => Err(format!("alice knows {other:?} as the direct chat")),
            }
        })
        .await
        .unwrap();
        assert_eq!(requester.direct_chat_with(&alice).await, chat);
    }
    assert_eq!(bobbi.direct_chat_id(carol.device_id()).await.unwrap(), None);

    alice.accept_contact(bobbi.agent_id()).await.unwrap();
    alice
        .send_message_raw(bobbi_chat, "hi".into())
        .await
        .unwrap();
    bobbi
        .send_message_raw(bobbi_chat, "hey".into())
        .await
        .unwrap();
    poll.consistency([&alice, &bobbi], &[bobbi_chat.into()])
        .await
        .unwrap();
    assert_eq!(alice.get_messages(bobbi_chat).await.unwrap().len(), 2);
    assert!(carol.get_messages(bobbi_chat).await.unwrap().is_empty());
}

/// The profile of whoever accepts reaches the space the requester created.
#[tokio::test(flavor = "multi_thread")]
async fn test_acceptor_profile_reaches_the_requesters_space() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let poll = PollConfig::seconds(20);
    let mailbox = mailbox_client::backends::mem::MemMailbox::<mailbox::MailboxOperation>::new();
    let alice = TestNode::new(mailbox_only_config(), "alice")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new(mailbox_only_config(), "bobbi")
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    let AddContactResult::NewRequest(chat) = bobbi.add_contact(qr).await.unwrap() else {
        panic!("bobbi's scan must send a request");
    };
    poll.wait_for(|| async {
        alice
            .accept_contact(bobbi.agent_id())
            .await
            .map_err(|err| format!("alice cannot accept yet: {err}"))
    })
    .await
    .unwrap();

    poll.wait_for(|| async {
        let published = profiles_in(&bobbi, alice.device_id(), chat).await;
        (published == 1).then_some(()).ok_or(format!(
            "bobbi holds {published} profiles of alice in the chat"
        ))
    })
    .await
    .unwrap();
}

/// Every start pushes my profile where it is missing. A chat that has it
/// gets no second one.
#[tokio::test(flavor = "multi_thread")]
async fn test_restart_pushes_no_second_profile() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let poll = PollConfig::seconds(20);
    let mailbox = mailbox_client::backends::mem::MemMailbox::<mailbox::MailboxOperation>::new();
    let alice = TestNode::new(mailbox_only_config(), "alice")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new(mailbox_only_config(), "bobbi")
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    let AddContactResult::NewRequest(chat) = bobbi.add_contact(qr).await.unwrap() else {
        panic!("bobbi's scan must send a request");
    };
    poll.wait_for(|| async {
        alice
            .accept_contact(bobbi.agent_id())
            .await
            .map_err(|err| format!("alice cannot accept yet: {err}"))
    })
    .await
    .unwrap();
    poll.wait_for(|| async {
        let published = profiles_in(&bobbi, alice.device_id(), chat).await;
        (published == 1)
            .then_some(())
            .ok_or("alice's profile has not arrived")
    })
    .await
    .unwrap();

    let alice = TestNode::new_at_path(mailbox_only_config(), "alice", alice.shutdown().await)
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new_at_path(mailbox_only_config(), "bobbi", bobbi.shutdown().await)
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    // Whatever a start pushes is published by now, and synced with the
    // messages below.
    for node in [&alice, &bobbi] {
        poll.wait_for(|| async {
            (!node.has_running_chat_tasks())
                .then_some(())
                .ok_or("still pushing or admitting")
        })
        .await
        .unwrap();
        node.send_message_raw(chat, "back".into()).await.unwrap();
    }
    for holder in [&alice, &bobbi] {
        poll.wait_for(|| async {
            let messages = holder.get_messages(chat).await.unwrap().len();
            (messages == 2).then_some(()).ok_or("a message is missing")
        })
        .await
        .unwrap();
    }
    for holder in [&alice, &bobbi] {
        for author in [&alice, &bobbi] {
            assert_eq!(profiles_in(holder, author.device_id(), chat).await, 1);
        }
    }
}

/// Alice accepts while Bobbi is away, so she is not admitted to his space and
/// cannot push her profile before she stops. Her next start makes up for it.
#[tokio::test(flavor = "multi_thread")]
async fn test_start_makes_up_for_a_profile_push_that_never_ran() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let poll = PollConfig::seconds(20);
    let mailbox = mailbox_client::backends::mem::MemMailbox::<mailbox::MailboxOperation>::new();
    let alice = TestNode::new(mailbox_only_config(), "alice")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new(mailbox_only_config(), "bobbi")
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    let AddContactResult::NewRequest(chat) = bobbi.add_contact(qr).await.unwrap() else {
        panic!("bobbi's scan must send a request");
    };
    poll.wait_for(|| async {
        alice
            .direct_chat_id(bobbi.device_id())
            .await
            .unwrap()
            .map(|_| ())
            .ok_or("bobbi's request has not reached alice")
    })
    .await
    .unwrap();
    let bobbi_agent = bobbi.agent_id();
    let bobbi_dir = bobbi.shutdown().await;

    // Her acceptance is the first operation on the reply inbox Bobbi made.
    let topics_before = mailbox.log_heights().await.len();
    alice.accept_contact(bobbi_agent).await.unwrap();
    poll.wait_for(|| async {
        (mailbox.log_heights().await.len() > topics_before)
            .then_some(())
            .ok_or("alice's acceptance has not reached the mailbox")
    })
    .await
    .unwrap();
    assert_eq!(profiles_in(&alice, alice.device_id(), chat).await, 0);
    let alice_dir = alice.shutdown().await;

    let bobbi = TestNode::new_at_path(mailbox_only_config(), "bobbi", bobbi_dir)
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let alice = TestNode::new_at_path(mailbox_only_config(), "alice", alice_dir)
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    poll.wait_for(|| async {
        let published = profiles_in(&bobbi, alice.device_id(), chat).await;
        (published == 1).then_some(()).ok_or(format!(
            "bobbi holds {published} profiles of alice in the chat"
        ))
    })
    .await
    .unwrap();
}

/// A read-only node (the push extension) leaves a missing profile push to
/// the app, also once it is admitted to the chat.
#[tokio::test(flavor = "multi_thread")]
async fn test_read_only_node_pushes_no_profile() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let poll = PollConfig::seconds(20);
    let mailbox = mailbox_client::backends::mem::MemMailbox::<mailbox::MailboxOperation>::new();
    let alice = TestNode::new(mailbox_only_config(), "alice")
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let bobbi = TestNode::new(mailbox_only_config(), "bobbi")
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    let qr = alice.create_add_contact_qr_code().await.unwrap();
    let AddContactResult::NewRequest(chat) = bobbi.add_contact(qr).await.unwrap() else {
        panic!("bobbi's scan must send a request");
    };
    poll.wait_for(|| async {
        alice
            .direct_chat_id(bobbi.device_id())
            .await
            .unwrap()
            .map(|_| ())
            .ok_or("bobbi's request has not reached alice")
    })
    .await
    .unwrap();
    let bobbi_agent = bobbi.agent_id();
    let bobbi_dir = bobbi.shutdown().await;

    let topics_before = mailbox.log_heights().await.len();
    alice.accept_contact(bobbi_agent).await.unwrap();
    poll.wait_for(|| async {
        (mailbox.log_heights().await.len() > topics_before)
            .then_some(())
            .ok_or("alice's acceptance has not reached the mailbox")
    })
    .await
    .unwrap();
    let alice_dir = alice.shutdown().await;

    let _bobbi = TestNode::new_at_path(mailbox_only_config(), "bobbi", bobbi_dir)
        .await
        .add_mailbox_client(mailbox.client())
        .await;
    let mut read_only = mailbox_only_config();
    read_only.read_only = true;
    read_only.enable_message_acks = false;
    let extension = TestNode::new_at_path(read_only, "alice-extension", alice_dir)
        .await
        .add_mailbox_client(mailbox.client())
        .await;

    poll.wait_for(|| async {
        let members = extension.space_members(chat.into()).await.unwrap();
        members
            .iter()
            .any(|(member, _)| *member == extension.device_id())
            .then_some(())
            .ok_or("alice is not admitted to the chat yet")
    })
    .await
    .unwrap();
    assert!(!extension.has_running_chat_tasks());
    assert_eq!(
        profiles_in(&extension, extension.device_id(), chat).await,
        0
    );
}

/// Alice and Bobbi scan each other's codes before either request arrives, so
/// each created a space for the chat. Both must end up talking in the same one.
#[tokio::test(flavor = "multi_thread")]
async fn test_crossed_requests_settle_on_one_direct_chat_space() {
    dashchat_node::testing::setup_tracing(&TRACING_FILTER, true);

    let poll = PollConfig::seconds(20);
    let mailbox = mailbox_client::backends::mem::MemMailbox::<mailbox::MailboxOperation>::new();
    let alice = TestNode::new(mailbox_only_config(), "alice").await;
    let bobbi = TestNode::new(mailbox_only_config(), "bobbi").await;

    let alice_qr = alice.create_add_contact_qr_code().await.unwrap();
    let bobbi_qr = bobbi.create_add_contact_qr_code().await.unwrap();
    let AddContactResult::NewRequest(alice_chat) = alice.add_contact(bobbi_qr).await.unwrap()
    else {
        panic!("alice's scan must send a request");
    };
    let AddContactResult::NewRequest(bobbi_chat) = bobbi.add_contact(alice_qr).await.unwrap()
    else {
        panic!("bobbi's scan must send a request");
    };
    assert_ne!(alice_chat, bobbi_chat);

    alice.add_mailbox_client(mailbox.client()).await;
    bobbi.add_mailbox_client(mailbox.client()).await;

    poll.wait_for(|| async {
        let alice_knows = alice
            .get_contacts()
            .await
            .unwrap()
            .contains(&bobbi.agent_id());
        let bobbi_knows = bobbi
            .get_contacts()
            .await
            .unwrap()
            .contains(&alice.agent_id());
        (alice_knows && bobbi_knows)
            .then_some(())
            .ok_or("the crossed requests have not made them contacts yet")
    })
    .await
    .unwrap();

    let chat = alice.direct_chat_with(&bobbi).await;
    assert_eq!(chat, bobbi.direct_chat_with(&alice).await);
    let requested_by_lower_device = if alice.device_id() < bobbi.device_id() {
        alice_chat
    } else {
        bobbi_chat
    };
    assert_eq!(chat, requested_by_lower_device);

    poll.wait_for(|| async {
        alice
            .send_message_raw(chat, "from alice".into())
            .await
            .map(|_| ())
            .map_err(|err| format!("alice cannot send yet: {err}"))
    })
    .await
    .unwrap();
    poll.wait_for(|| async {
        bobbi
            .send_message_raw(chat, "from bobbi".into())
            .await
            .map(|_| ())
            .map_err(|err| format!("bobbi cannot send yet: {err}"))
    })
    .await
    .unwrap();
    poll.consistency([&alice, &bobbi], &[chat.into()])
        .await
        .unwrap();
    assert_eq!(alice.get_messages(chat).await.unwrap().len(), 2);
    // Whoever created the space accepted in it too, and pushed one profile.
    for holder in [&alice, &bobbi] {
        for author in [&alice, &bobbi] {
            assert_eq!(profiles_in(holder, author.device_id(), chat).await, 1);
        }
    }
}
