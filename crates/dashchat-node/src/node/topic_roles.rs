use super::*;

impl Node {
    /// Whether `payload` may be written to `topic`, going by the role we
    /// subscribed to the topic with.
    pub(super) async fn fits_topic(
        &self,
        topic: TopicId,
        payload: &Payload,
    ) -> anyhow::Result<bool> {
        let Some(role) = self.local_store.topic_role(topic).await? else {
            return Ok(false);
        };
        Ok(match (role, payload) {
            (TopicRole::Inbox(_), payload) => matches!(payload, Payload::Inbox(_)),
            (TopicRole::Space(_), Payload::Inbox(_)) => false,
            (TopicRole::Space(role), Payload::DeviceGroup(_)) => role == SpaceRole::DeviceGroup,
            (TopicRole::Space(role), Payload::Chat(payload)) => chat_payload_fits(role, payload),
        })
    }
}

fn chat_payload_fits(role: SpaceRole, payload: &ChatPayload) -> bool {
    match payload {
        ChatPayload::JoinGroup { .. } => role == SpaceRole::DirectChat,
        ChatPayload::GroupInfo(_) | ChatPayload::IntroduceAgents { .. } => {
            role == SpaceRole::GroupChat
        }
        ChatPayload::Message(_)
        | ChatPayload::EditMessage { .. }
        | ChatPayload::DeleteMessage { .. }
        | ChatPayload::Reaction(_)
        | ChatPayload::SetProfile(_)
        | ChatPayload::MessageAck { .. } => role != SpaceRole::DeviceGroup,
    }
}

#[cfg(test)]
mod tests {
    use crate::stores::{SpaceRole, TopicRole};
    use crate::testing::*;
    use crate::topic::kind;
    use crate::*;
    use mailbox_client::backends::mem::MemMailbox;
    use std::collections::BTreeMap;

    async fn node() -> TestNode {
        TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), "alice").await
    }

    async fn advertised_inbox(node: &TestNode) -> Topic<kind::Inbox> {
        node.create_add_contact_qr_code().await.unwrap();
        let inboxes = node
            .local_store
            .get_advertised_inbox_topics()
            .await
            .unwrap();
        inboxes.first().unwrap().topic
    }

    fn stranger() -> (DeviceId, AgentId) {
        let key = || p2panda::SigningKey::generate().verifying_key();
        (DeviceId::from(key()), AgentId::from(ActorId::from(key())))
    }

    fn introduce(device: DeviceId, agent: AgentId) -> Payload {
        Payload::Chat(ChatPayload::IntroduceAgents {
            agents: BTreeMap::from([(device, agent)]),
        })
    }

    /// Anyone who holds a contact code can write to its inbox, so an
    /// invitation written there in the clear must not be followed.
    #[tokio::test(flavor = "multi_thread")]
    async fn group_invitation_on_an_inbox_is_ignored() {
        let alice = node().await;
        let inbox = advertised_inbox(&alice).await;
        let group = ChatId::random();

        alice
            .publish(
                inbox,
                Payload::Chat(ChatPayload::JoinGroup {
                    chat_id: group,
                    add_member_operation_hash: p2panda::Hash::digest(b"none"),
                }),
                None,
            )
            .await
            .unwrap();

        assert!(!alice.subscribed_spaces().await.unwrap().contains(&group));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn agent_introduction_on_an_inbox_is_ignored() {
        let alice = node().await;
        let inbox = advertised_inbox(&alice).await;
        let (device, agent) = stranger();

        alice
            .publish(inbox, introduce(device, agent), None)
            .await
            .unwrap();

        assert_eq!(alice.lookup_contact(device).await.unwrap(), None);
        assert!(alice.get_groups().await.unwrap().is_empty());
    }

    /// Only the creation of a group chat introduces agents, and it is what
    /// lists the chat as a group. A direct chat must stay one whatever its
    /// members write into it.
    #[tokio::test(flavor = "multi_thread")]
    async fn agent_introduction_in_a_direct_chat_is_ignored() {
        let alice = node().await;
        let (chat, _) = alice
            .create_and_register_space(SpaceRole::DirectChat)
            .await
            .unwrap();
        let (device, agent) = stranger();

        alice
            .publish(chat, introduce(device, agent), None)
            .await
            .unwrap();

        assert_eq!(alice.lookup_contact(device).await.unwrap(), None);
        assert!(alice.get_groups().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn group_invitation_in_a_group_chat_is_ignored() {
        let alice = node().await;
        let chat = alice.create_chat_group(BTreeMap::new()).await.unwrap();
        let group = ChatId::random();

        alice
            .publish(
                chat,
                Payload::Chat(ChatPayload::JoinGroup {
                    chat_id: group,
                    add_member_operation_hash: p2panda::Hash::digest(b"none"),
                }),
                None,
            )
            .await
            .unwrap();

        assert!(!alice.subscribed_spaces().await.unwrap().contains(&group));
    }

    /// What each role is for still gets through: the invitation in the direct
    /// chat is followed, and the group's info and introductions are taken in.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_invited_contact_joins_the_group_and_reads_its_info() {
        let mailbox = MemMailbox::<crate::mailbox::MailboxOperation>::new();
        let alice = node().await.add_mailbox_client(mailbox.client()).await;
        let bobbi = node().await.add_mailbox_client(mailbox.client()).await;
        alice
            .behavior()
            .initiate_and_establish_contact(&bobbi)
            .await
            .unwrap();

        let group = alice
            .create_chat_group(BTreeMap::from([(
                *bobbi.device_id(),
                p2panda_auth::Access::write(),
            )]))
            .await
            .unwrap();
        let info = GroupInfo {
            name: "climbing".into(),
            description: None,
            image: None,
        };
        alice.set_group_info(group, info.clone()).await.unwrap();

        PollConfig::seconds(20)
            .wait_for(|| async {
                let held = bobbi.get_group_info(group.into()).await.unwrap();
                (held.as_ref() == Some(&info))
                    .then_some(())
                    .ok_or("bobbi does not hold the group's info yet")
            })
            .await
            .unwrap();
        assert_eq!(bobbi.get_groups().await.unwrap(), vec![group]);
        assert_eq!(
            bobbi.local_store.topic_role(group.into()).await.unwrap(),
            Some(TopicRole::Space(SpaceRole::GroupChat))
        );
        let direct = bobbi.direct_chat_with(&alice).await;
        assert_eq!(
            bobbi.local_store.topic_role(direct.into()).await.unwrap(),
            Some(TopicRole::Space(SpaceRole::DirectChat))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_written_to_a_topic_held_with_no_role_is_taken_in() {
        let alice = node().await;
        let inbox = Topic::inbox();
        alice.initialize_stream(*inbox).await.unwrap();
        let (device, agent) = stranger();

        alice
            .publish(inbox, introduce(device, agent), None)
            .await
            .unwrap();

        assert_eq!(alice.lookup_contact(device).await.unwrap(), None);
    }

    /// The role a space was first subscribed with stands: an invitation that
    /// names our direct chat as a group does not turn it into one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_space_keeps_the_role_it_was_subscribed_with() {
        let alice = node().await;
        let (chat, _) = alice
            .create_and_register_space(SpaceRole::DirectChat)
            .await
            .unwrap();

        alice.join_chat_group(chat).await.unwrap();

        assert_eq!(
            alice.local_store.topic_role(chat.into()).await.unwrap(),
            Some(TopicRole::Space(SpaceRole::DirectChat))
        );
    }
}
