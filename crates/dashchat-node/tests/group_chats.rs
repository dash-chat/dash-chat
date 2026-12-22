//! NOTE: these tests don't test the full proper friendship flow
//! in that they don't use the inbox.

#![cfg(test)]

use dashchat_node::membership::{action_adds_member, membership_action};
use dashchat_node::{testing::*, *};

use maplit::{btreemap, btreeset};
use p2panda_auth::Access;
use std::collections::BTreeSet;

fn format_members(members: &BTreeSet<(DeviceId, Access)>, labels: &[(&DeviceId, &str)]) -> String {
    let entries: Vec<String> = members
        .iter()
        .map(|(id, access)| {
            let name = labels
                .iter()
                .find(|(did, _)| *did == id)
                .map(|(_, name)| *name)
                .unwrap_or("unknown");
            let level = format!("{:?}", access.level).to_lowercase();
            format!("{name}:{level}")
        })
        .collect();
    format!("{{{}}}", entries.join(", "))
}

async fn assert_group_members(
    poll: &PollConfig,
    nodes: &[(&TestNode, &str)],
    chat_id: ChatId,
    expected: BTreeSet<(DeviceId, Access)>,
) {
    let label_ids: Vec<(DeviceId, &str)> = nodes
        .iter()
        .map(|(n, name)| (n.device_id(), *name))
        .collect();
    let labels: Vec<(&DeviceId, &str)> = label_ids.iter().map(|(id, name)| (id, *name)).collect();

    let result = poll
        .wait_for(|| async {
            let members: Vec<_> = futures::future::join_all(
                nodes
                    .iter()
                    .map(|(n, _)| async { n.get_group_members(chat_id).await.unwrap() }),
            )
            .await;
            members
                .iter()
                .all(|m| *m == expected)
                .then_some(())
                .ok_or_else(|| members.clone())
        })
        .await;

    if let Err(members) = result {
        let expected_str = format_members(&expected, &labels);
        let actual_strs: Vec<String> = nodes
            .iter()
            .zip(members.iter())
            .map(|((_, name), m)| format!("{name}: {}", format_members(m, &labels)))
            .collect();
        panic!(
            "Expected group members {expected_str}, but was:\n  {}",
            actual_strs.join("\n  ")
        );
    }
}

fn setup() {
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
}

async fn make_node(mailbox: &TestMailbox, name: &str) -> TestNode {
    let result = TestNode::new(NodeConfig::testing(), name)
        .await
        .add_mailbox(mailbox)
        .await;
    println!("Node {}: {}", name, result.device_id());
    result
}

#[tokio::test(flavor = "multi_thread")]
async fn test_direct_chat() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice.direct_chat_with(&bobbi).await;
    assert_eq!(chat_id, bobbi.direct_chat_with(&alice).await);

    assert!(alice.subscribed_topics().await.contains(&chat_id));
    assert!(bobbi.subscribed_topics().await.contains(&chat_id));

    alice
        .send_message_raw(chat_id, "Hello".into())
        .await
        .unwrap();

    poll.wait_for(|| async {
        let msgs = [
            alice.get_messages(chat_id).await.unwrap().len(),
            bobbi.get_messages(chat_id).await.unwrap().len(),
        ];
        msgs.iter().all(|m| *m == 1).then_some(()).ok_or(msgs)
    })
    .await
    .unwrap();

    let alice_messages = alice.get_messages(chat_id).await.unwrap();
    let bobbi_messages = bobbi.get_messages(chat_id).await.unwrap();

    assert_eq!(alice_messages, bobbi_messages);
    assert_eq!(
        bobbi_messages.first().map(|m| m.content.clone()),
        Some("Hello".into())
    );

    // A direct chat must never be registered as a group chat.
    for node in [&alice, &bobbi] {
        let ids = node.projection.get_group_chat_ids().await.unwrap();
        assert!(!ids.contains(&chat_id));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn test_p2p_direct_chat() {
    dashchat_node::testing::setup_tracing(&["dashchat=info"], true);

    let network_id = p2panda::Topic::random();

    let mut config = NodeConfig::testing();
    config.network_id = network_id.into();

    let alice = TestNode::new(config.clone(), "alice").await;
    let bobbi = TestNode::new(config.clone(), "bobbi").await;

    // Faster and more reliable than testing mDNS discovery.
    introduce_peers([&alice, &bobbi]).await.unwrap();

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice.direct_chat_with(&bobbi).await;
    assert_eq!(chat_id, bobbi.direct_chat_with(&alice).await);

    assert!(alice.subscribed_topics().await.contains(&chat_id));
    assert!(bobbi.subscribed_topics().await.contains(&chat_id));

    let message = "Hello";
    alice
        .send_message_raw(chat_id, "Hello".into())
        .await
        .unwrap();

    for mut rx in [alice.watcher.lock().await, bobbi.watcher.lock().await] {
        while let Some(notification) = rx.recv().await {
            let payload = notification.op().as_ref().and_then(|n| n.payload.as_ref());
            if let Some(Payload::Chat(ChatPayload::Message(content))) = payload {
                assert_eq!(message, content.message());
                break;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn test_group_chat() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    let cammy = make_node(&mailbox, "cammy").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    cammy
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::manage(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    alice
        .send_message_raw(chat_id, "Hello".into())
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

    bobbi
        .add_group_member(chat_id, *cammy.device_id(), p2panda_auth::Access::write())
        .await
        .unwrap();

    cammy
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi, &cammy], &[chat_id.into()])
        .await
        .unwrap();

    poll.wait_for(|| async {
        let msgs = [
            alice.get_messages(chat_id).await.unwrap().len(),
            bobbi.get_messages(chat_id).await.unwrap().len(),
            cammy.get_messages(chat_id).await.unwrap().len(),
        ];
        msgs.iter().all(|m| *m == 1).then_some(()).ok_or(msgs)
    })
    .await
    .unwrap();

    let expected_members = btreeset![
        (alice.device_id(), Access::manage()),
        (bobbi.device_id(), Access::manage()),
        (cammy.device_id(), Access::write()),
    ];

    assert_group_members(
        &poll,
        &[(&alice, "alice"), (&bobbi, "bobbi"), (&cammy, "cammy")],
        chat_id,
        expected_members.clone(),
    )
    .await;

    let alice_messages = alice.get_messages(chat_id).await.unwrap();
    let bobbi_messages = bobbi.get_messages(chat_id).await.unwrap();
    let cammy_messages = cammy.get_messages(chat_id).await.unwrap();

    let alice_members = alice.get_group_members(chat_id).await.unwrap();
    let bobbi_members = bobbi.get_group_members(chat_id).await.unwrap();
    let cammy_members = cammy.get_group_members(chat_id).await.unwrap();

    assert_eq!(alice_members, expected_members);
    assert_eq!(bobbi_members, expected_members);
    assert_eq!(cammy_members, expected_members);

    assert_eq!(alice_messages, bobbi_messages);
    assert_eq!(alice_messages, cammy_messages);
    assert_eq!(
        bobbi_messages.first().map(|m| m.content.clone()),
        Some("Hello".into())
    );

    // Ensure that the two members who aren't contacts can see each others'
    // profiles: each pushed theirs into the group on creating or joining it.
    let named = |name: &str| Profile {
        name: name.to_string().into(),
        surname: None,
        avatar: None,
        about: None,
    };
    poll.wait_for(|| async {
        let alice_profile = cammy.get_profile(alice.agent_id()).await.unwrap();
        let cammy_profile = alice.get_profile(cammy.agent_id()).await.unwrap();
        if alice_profile.as_ref() == Some(&named("alice"))
            && cammy_profile.as_ref() == Some(&named("cammy"))
        {
            Ok(())
        } else {
            Err(format!(
                "alice: {alice_profile:?}, cammy: {cammy_profile:?}"
            ))
        }
    })
    .await
    .unwrap();

    // shutdown alice

    let alice_dir = alice.shutdown().await;
    let alice = TestNode::new_at_path(NodeConfig::testing(), "alice", alice_dir).await;
    let alice_members = alice.get_group_members(chat_id).await.unwrap();
    assert_eq!(alice_members, expected_members);
}

/// A restarted node must rejoin its group chats as spaces, not plain streams.
#[tokio::test(flavor = "multi_thread")]
async fn test_group_chat_space_survives_restart() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    let alice_dir = alice.shutdown().await;
    let alice = TestNode::new_at_path(NodeConfig::testing(), "alice", alice_dir)
        .await
        .add_mailbox(&mailbox)
        .await;

    // Fails with `NotASpace` if the restart opened the chat as a plain stream.
    alice
        .join_space(chat_id, SpaceType::GroupChat)
        .await
        .unwrap();

    alice
        .send_message_raw(chat_id, "after restart".into())
        .await
        .unwrap();

    poll.wait_for(|| async {
        let msgs = bobbi.get_messages(chat_id).await.unwrap().len();
        (msgs == 1).then_some(()).ok_or(msgs)
    })
    .await
    .unwrap();
}

/// The app asks for a chat's authors as soon as it launches, while its node is still
/// rejoining the stored spaces in the background.
#[tokio::test(flavor = "multi_thread")]
async fn test_chat_authors_are_readable_while_stored_spaces_are_rejoined() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    alice
        .send_message_raw(chat_id, "before restart".into())
        .await
        .unwrap();

    poll.wait_for(|| async {
        let msgs = bobbi.get_messages(chat_id).await.unwrap().len();
        (msgs == 1).then_some(()).ok_or(msgs)
    })
    .await
    .unwrap();

    let bobbi_dir = bobbi.shutdown().await;
    let mut app_config = NodeConfig::testing();
    app_config.defer_stored_topics_initialization = true;
    let bobbi = TestNode::new_at_path(app_config, "bobbi", bobbi_dir).await;

    let message_log = bobbi.app_message_log_id(chat_id.into()).await.unwrap();
    let authors = bobbi
        .op_store
        .get_authors(message_log.clone())
        .await
        .unwrap();
    assert!(
        authors.contains(&alice.device_id()),
        "expected alice among the chat's authors, got {authors:?}"
    );

    let alice_log = bobbi
        .op_store
        .get_log(&alice.device_id(), &message_log, None)
        .await
        .unwrap();
    assert!(!alice_log.is_empty(), "alice's messages read back empty");
    assert!(
        alice_log.iter().all(|op| op.body.is_ok()),
        "some of alice's messages read back undecryptable"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn test_group_chat_registered_in_op_projection() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::manage(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    for node in [&alice, &bobbi] {
        poll.wait_for(|| async {
            let ids = node.projection.get_group_chat_ids().await.unwrap();
            ids.contains(&chat_id).then_some(()).ok_or(ids)
        })
        .await
        .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn test_an_invitation_lists_the_group_and_joins_its_space() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::manage(),
        })
        .await
        .unwrap();
    let info = GroupInfo {
        name: "book club".to_string().into(),
        description: None,
        image: None,
    };
    alice.set_group_info(chat_id, info.clone()).await.unwrap();

    poll.wait_for(|| async {
        let ids = bobbi.get_groups().await.unwrap();
        ids.contains(&chat_id).then_some(()).ok_or(ids)
    })
    .await
    .unwrap();
    poll.wait_for(|| async {
        let held = bobbi.local_store.topic_type(chat_id.into()).await.unwrap();
        (held == Some(TopicType::GroupChat))
            .then_some(())
            .ok_or(held)
    })
    .await
    .unwrap();
    poll.wait_for(|| async {
        let read = bobbi.get_group_info(chat_id.into()).await.unwrap();
        (read.as_ref() == Some(&info)).then_some(()).ok_or(read)
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn test_admin_removes_themself_when_they_are_the_only_member() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;

    let chat_id = alice
        .create_chat_group(btreemap! {})
        .await
        .unwrap()
        .alias_named("groupchat");

    alice
        .remove_group_member(chat_id, *alice.device_id())
        .await
        .unwrap_or_else(|err| panic!("Failed with: {err}"));

    assert_group_members(&poll, &[(&alice, "alice")], chat_id, btreeset![]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn test_admin_removes_themself_there_is_another_admin() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::manage(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();
    // The chat log and the space's control log arrive separately: wait until
    // bobbi's node knows he is a member who can act.
    assert_group_members(
        &poll,
        &[(&bobbi, "bobbi")],
        chat_id,
        btreeset![
            (alice.device_id(), Access::manage()),
            (bobbi.device_id(), Access::manage()),
        ],
    )
    .await;

    bobbi
        .remove_group_member(chat_id, *bobbi.device_id())
        .await
        .unwrap();

    // No consistency check: alice's ops after the removal are encrypted to a secret bobbi
    // no longer holds, so he never processes them.
    assert_group_members(
        &poll,
        &[(&alice, "alice"), (&bobbi, "bobbi")],
        chat_id,
        btreeset![(alice.device_id(), Access::manage())],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn test_admin_cant_remove_themself_when_they_are_the_only_admin() {
    setup();

    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    let result = alice.remove_group_member(chat_id, *alice.device_id()).await;

    assert!(
        result.is_err(),
        "expected error when last admin tries to remove themselves, but got ok"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn test_non_admin_removes_themself() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    // bobbi removes herself from the group
    bobbi
        .remove_group_member(chat_id, *bobbi.device_id())
        .await
        .unwrap();

    // No consistency check: alice's ops after the removal are encrypted to a secret bobbi
    // no longer holds, so he never processes them.
    assert_group_members(
        &poll,
        &[(&alice, "alice"), (&bobbi, "bobbi")],
        chat_id,
        btreeset![(alice.device_id(), Access::manage())],
    )
    .await;
}

/// Bobbi leaves right after messaging, so alice's debounced ack of the message is published
/// after the removal, encrypted to a secret bobbi no longer holds.
#[tokio::test(flavor = "multi_thread")]
async fn test_member_removes_themself_before_their_message_is_acked() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    bobbi.send_message_raw(chat_id, "bye".into()).await.unwrap();
    bobbi
        .remove_group_member(chat_id, *bobbi.device_id())
        .await
        .unwrap();

    assert_group_members(
        &poll,
        &[(&alice, "alice"), (&bobbi, "bobbi")],
        chat_id,
        btreeset![(alice.device_id(), Access::manage())],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn test_admin_removes_non_admin() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    alice
        .remove_group_member(chat_id, *bobbi.device_id())
        .await
        .unwrap();

    // No consistency check: alice's ops after the removal are encrypted to a secret bobbi
    // no longer holds, so he never processes them.
    assert_group_members(
        &poll,
        &[(&alice, "alice"), (&bobbi, "bobbi")],
        chat_id,
        btreeset![(alice.device_id(), Access::manage())],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn test_non_admin_cannot_remove_admin() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let andi = make_node(&mailbox, "andi").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&andi)
        .await
        .unwrap();
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *andi.device_id() => p2panda_auth::Access::manage(),
            *bobbi.device_id() => p2panda_auth::Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    andi.behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();
    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &andi, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    let result = bobbi.remove_group_member(chat_id, *alice.device_id()).await;
    assert!(
        result.is_err(),
        "expected the space to reject a removal by a non-admin, but got ok"
    );

    assert_group_members(
        &poll,
        &[(&alice, "alice"), (&andi, "andi"), (&bobbi, "bobbi")],
        chat_id,
        btreeset![
            (alice.device_id(), Access::manage()),
            (andi.device_id(), Access::manage()),
            (bobbi.device_id(), Access::write()),
        ],
    )
    .await;
}

/// Joining a group announces it, and a membership change announces that: the
/// group list and member list in the UI refresh from these alone.
#[tokio::test(flavor = "multi_thread")]
async fn test_group_events() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    let cammy = make_node(&mailbox, "cammy").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    alice
        .behavior()
        .initiate_and_establish_contact(&cammy)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => Access::manage(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    let added = bobbi
        .watcher
        .lock()
        .await
        .watch_mapped(
            std::time::Duration::from_secs(30),
            |n: &Notification| match n {
                Notification::System(SystemNotification::GroupChatAdded { chat_id }) => {
                    Some(*chat_id)
                }
                _ => None,
            },
        )
        .await
        .expect("bobbi is told the group chat was added");
    assert_eq!(added, chat_id);

    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    alice
        .add_group_member(chat_id, *cammy.device_id(), Access::write())
        .await
        .unwrap();

    bobbi
        .watcher
        .lock()
        .await
        .watch_mapped(
            std::time::Duration::from_secs(30),
            |n: &Notification| match n {
                Notification::System(SystemNotification::Membership { topic, header })
                    if *topic == chat_id.into()
                        && membership_action(header)
                            .is_some_and(|a| action_adds_member(&a, cammy.device_id())) =>
                {
                    Some(())
                }
                _ => None,
            },
        )
        .await
        .expect("bobbi is handed the operation adding cammy");

    let changed = bobbi
        .watcher
        .lock()
        .await
        .watch_mapped(
            std::time::Duration::from_secs(30),
            |n: &Notification| match n {
                Notification::System(SystemNotification::GroupMembersChanged { chat_id }) => {
                    Some(*chat_id)
                }
                _ => None,
            },
        )
        .await
        .expect("bobbi is told the members changed");
    assert_eq!(changed, chat_id);

    let introduced = bobbi
        .watcher
        .lock()
        .await
        .watch_mapped(
            std::time::Duration::from_secs(30),
            |n: &Notification| match n {
                Notification::System(SystemNotification::AgentsIntroduced { agents }) => {
                    agents.get(&(*cammy.device_id()).into()).copied()
                }
                _ => None,
            },
        )
        .await
        .expect("bobbi is told which agent the added device belongs to");
    assert_eq!(introduced, cammy.agent_id());
}

/// The next invitation `node` is notified of, passing over any naming `skip`: an earlier
/// invitation can be announced again before a later one arrives.
async fn next_invitation(node: &TestNode, skip: Option<p2panda::Hash>) -> (ChatId, p2panda::Hash) {
    node.watcher
        .lock()
        .await
        .watch_mapped(
            std::time::Duration::from_secs(30),
            |n: &Notification| match n.op()?.payload.as_ref()? {
                Payload::Chat(ChatPayload::JoinGroup {
                    chat_id,
                    add_member_operation_hash,
                }) if Some(*add_member_operation_hash) != skip => {
                    Some((*chat_id, *add_member_operation_hash))
                }
                _ => None,
            },
        )
        .await
        .expect("an invitation arrives")
}

async fn adds_member(node: &TestNode, operation: p2panda::Hash, member: DeviceId) -> bool {
    let operation = node
        .op_store
        .get_operation(&operation)
        .await
        .unwrap()
        .unwrap();
    membership_action(&operation.header).is_some_and(|action| action_adds_member(&action, member))
}

/// After a removal the invitee still holds the operation that added it the
/// first time, so an invitation names the one it is about.
#[tokio::test(flavor = "multi_thread")]
async fn test_invitation_names_the_operation_adding_the_invitee() {
    setup();

    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => Access::write(),
        })
        .await
        .unwrap();
    let (invited_to, create) = next_invitation(&bobbi, None).await;
    assert_eq!(invited_to, chat_id);
    assert!(adds_member(&alice, create, bobbi.device_id()).await);

    alice
        .remove_group_member(chat_id, *bobbi.device_id())
        .await
        .unwrap();
    alice
        .add_group_member(chat_id, *bobbi.device_id(), Access::write())
        .await
        .unwrap();
    let (invited_to, re_add) = next_invitation(&bobbi, Some(create)).await;
    assert_eq!(invited_to, chat_id);
    assert!(adds_member(&alice, re_add, bobbi.device_id()).await);
}

/// The kinds of group-control actions in `node`'s view of `chat_id`, in log order per author.
async fn control_action_kinds(node: &TestNode, chat_id: ChatId) -> Vec<String> {
    node.get_group_control_ops(chat_id)
        .await
        .unwrap()
        .iter()
        .filter_map(|op| membership_action(&op.header))
        .map(|action| match action {
            p2panda_auth::group::GroupAction::Create { .. } => "create".to_string(),
            p2panda_auth::group::GroupAction::Add { .. } => "add".to_string(),
            p2panda_auth::group::GroupAction::Remove { .. } => "remove".to_string(),
            other => format!("{other:?}"),
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn test_group_control_ops_are_served_to_every_member() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    let expected = vec!["create".to_string(), "add".to_string()];
    poll.wait_for(|| async {
        let kinds = [
            control_action_kinds(&alice, chat_id).await,
            control_action_kinds(&bobbi, chat_id).await,
        ];
        kinds
            .iter()
            .all(|k| *k == expected)
            .then_some(())
            .ok_or(kinds)
    })
    .await
    .unwrap();

    let ops = alice.get_group_control_ops(chat_id).await.unwrap();
    assert!(
        ops.iter()
            .all(|op| op.header.verifying_key == *alice.device_id())
    );
    assert!(ops.iter().all(|op| matches!(op.body, Ok(None))));
}

#[tokio::test(flavor = "multi_thread")]
async fn test_members_of_a_left_group_survive_restart() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    bobbi
        .remove_group_member(chat_id, *bobbi.device_id())
        .await
        .unwrap();

    let expected = btreeset![(alice.device_id(), Access::manage())];
    assert_group_members(&poll, &[(&bobbi, "bobbi")], chat_id, expected.clone()).await;

    let bobbi_dir = bobbi.shutdown().await;
    let bobbi = TestNode::new_at_path(NodeConfig::testing(), "bobbi", bobbi_dir)
        .await
        .add_mailbox(&mailbox)
        .await;

    let started = std::time::Instant::now();
    let members = bobbi.get_group_members(chat_id).await.unwrap();
    assert_eq!(members, expected);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "members of a left group must not wait for a join that never comes"
    );
}

/// A member added to a group after a media message was sent can still decrypt
/// the media: the welcome carries the space's whole secret bundle, and the
/// blob's metadata pins the secret it was encrypted with.
#[tokio::test(flavor = "multi_thread")]
async fn late_joiner_decrypts_pre_join_media() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    let cammy = make_node(&mailbox, "cammy").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    cammy
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::manage(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    let photo_bytes = rand::random::<[u8; 8192]>().to_vec();
    let media = OutgoingMedia::Photos {
        photos: vec![OutgoingPhoto {
            data: photo_bytes.clone().into(),
            name: "pic.png".into(),
            mime_type: "image/png".into(),
            width: 640,
            height: 480,
        }],
    };
    alice
        .send_message(chat_id, "pre-join photo", Some(media), None)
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

    // Cammy joins only after the media message exists.
    bobbi
        .add_group_member(chat_id, *cammy.device_id(), Access::write())
        .await
        .unwrap();
    cammy
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();
    poll.consistency([&alice, &bobbi, &cammy], &[chat_id.into()])
        .await
        .unwrap();

    let meta = cammy
        .get_messages(chat_id)
        .await
        .unwrap()
        .into_iter()
        .find_map(|m| m.content.media().cloned())
        .expect("media metadata present on cammy's copy of the message");

    poll.wait_for(|| async {
        cammy
            .load_media(meta.clone())
            .await
            .map(|_| ())
            .map_err(|err| format!("blob not downloaded or decrypted yet: {err:?}"))
    })
    .await
    .unwrap();

    let OutgoingMedia::Photos { photos } = cammy.load_media(meta).await.unwrap() else {
        panic!("expected a photo attachment");
    };
    assert_eq!(*photos[0].data, photo_bytes);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_admin_promotes_member_to_admin() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    alice
        .promote_group_member_to_admin(chat_id, *bobbi.device_id())
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi], &[chat_id.into()])
        .await
        .unwrap();

    assert_group_members(
        &poll,
        &[(&alice, "alice"), (&bobbi, "bobbi")],
        chat_id,
        btreeset![
            (alice.device_id(), Access::manage()),
            (bobbi.device_id(), Access::manage()),
        ],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn test_non_admin_cannot_promote_member_to_admin() {
    setup();

    let poll = PollConfig::default();
    let mailbox = TestMailbox::from_env();
    let alice = make_node(&mailbox, "alice").await;
    let bobbi = make_node(&mailbox, "bobbi").await;
    let cammy = make_node(&mailbox, "cammy").await;

    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await
        .unwrap();
    alice
        .behavior()
        .initiate_and_establish_contact(&cammy)
        .await
        .unwrap();

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => p2panda_auth::Access::write(),
            *cammy.device_id() => p2panda_auth::Access::write(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");

    bobbi
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();
    cammy
        .behavior()
        .accept_next_group_invitation()
        .await
        .unwrap();

    poll.consistency([&alice, &bobbi, &cammy], &[chat_id.into()])
        .await
        .unwrap();

    let result = bobbi
        .promote_group_member_to_admin(chat_id, *cammy.device_id())
        .await;
    assert!(
        result.is_err(),
        "Expected the promote call to be refused for a non-admin"
    );

    assert_group_members(
        &poll,
        &[(&alice, "alice"), (&bobbi, "bobbi"), (&cammy, "cammy")],
        chat_id,
        btreeset![
            (alice.device_id(), Access::manage()),
            (bobbi.device_id(), Access::write()),
            (cammy.device_id(), Access::write()),
        ],
    )
    .await;
}

/// Catching up from the mailbox, a node is handed each author's log whole. When
/// two admins took turns, whichever log comes first holds a change that depends
/// on one in the other, so the orderer has to hold it back and release it later.
#[tokio::test(flavor = "multi_thread")]
async fn test_member_removed_while_offline_after_admins_took_turns() {
    setup();

    let poll = PollConfig::default();
    let config = NodeConfig::testing().no_p2p();
    let mailbox = TestMailbox::from_env();
    let alice = TestNode::new(config.clone(), "alice")
        .await
        .add_mailbox(&mailbox)
        .await;
    let bobbi = TestNode::new(config.clone(), "bobbi")
        .await
        .add_mailbox(&mailbox)
        .await;
    let cammy = TestNode::new(config.clone(), "cammy")
        .await
        .add_mailbox(&mailbox)
        .await;
    let danny = TestNode::new(config.clone(), "danny")
        .await
        .add_mailbox(&mailbox)
        .await;
    for other in [&bobbi, &cammy, &danny] {
        alice
            .behavior()
            .initiate_and_establish_contact(other)
            .await
            .unwrap();
    }

    let chat_id = alice
        .create_chat_group(btreemap! {
            *bobbi.device_id() => Access::write(),
            *cammy.device_id() => Access::manage(),
        })
        .await
        .unwrap()
        .alias_named("groupchat");
    for member in [&bobbi, &cammy] {
        member
            .behavior()
            .accept_next_group_invitation()
            .await
            .unwrap();
    }
    poll.consistency([&alice, &bobbi, &cammy], &[chat_id.into()])
        .await
        .unwrap();

    let bobbi_device_id = bobbi.device_id();
    let bobbi_store_dir = bobbi.shutdown().await;

    alice
        .add_group_member(chat_id, *danny.device_id(), Access::write())
        .await
        .unwrap();
    poll.consistency([&alice, &cammy], &[chat_id.into()])
        .await
        .unwrap();
    cammy
        .remove_group_member(chat_id, *danny.device_id())
        .await
        .unwrap();
    poll.consistency([&alice, &cammy], &[chat_id.into()])
        .await
        .unwrap();
    alice
        .remove_group_member(chat_id, *bobbi_device_id)
        .await
        .unwrap();
    poll.consistency([&alice, &cammy], &[chat_id.into()])
        .await
        .unwrap();

    let bobbi = TestNode::new_at_path(config, "bobbi", bobbi_store_dir)
        .await
        .add_mailbox(&mailbox)
        .await;

    assert_group_members(
        &poll,
        &[(&alice, "alice"), (&cammy, "cammy"), (&bobbi, "bobbi")],
        chat_id,
        btreeset![
            (alice.device_id(), Access::manage()),
            (cammy.device_id(), Access::manage()),
        ],
    )
    .await;
}
