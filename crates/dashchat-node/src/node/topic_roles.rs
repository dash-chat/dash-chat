use p2panda::streams::ProcessedOperation;
use p2panda_core::Body;

use super::*;

impl Node {
    /// The payload `operation` carries, if it is one that the role we hold
    /// its topic with lets it carry.
    pub(super) async fn payload_in_scope(
        &self,
        operation: &ProcessedOperation<WireBody>,
    ) -> anyhow::Result<Option<Payload>> {
        let Some(role) = self.local_store.topic_role(operation.topic()).await? else {
            return Ok(None);
        };
        Ok(Payload::from_wire(role, operation.message()).ok())
    }

    /// Read the stored body of an operation in `topic`, as what the role we
    /// hold the topic with lets it carry.
    pub async fn decode_payload(&self, topic: TopicId, body: &Body) -> anyhow::Result<Payload> {
        let role = self
            .local_store
            .topic_role(topic)
            .await?
            .ok_or_else(|| anyhow::anyhow!("reading from a topic held with no role"))?;
        Ok(Payload::from_wire_bytes(role, &body.to_bytes())?)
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

    /// The body of an invitation to `group`, as a direct chat carries it.
    fn invitation_to(group: ChatId) -> WireBody {
        Payload::Chat(ChatPayload::JoinGroup {
            chat_id: group,
            add_member_operation_hash: p2panda::Hash::digest(b"none"),
        })
        .to_wire(TopicRole::Space(SpaceRole::DirectChat))
        .unwrap()
    }

    /// Anyone who holds a contact code can write to its inbox, so an
    /// invitation written there in the clear must not be followed.
    #[tokio::test(flavor = "multi_thread")]
    async fn group_invitation_on_an_inbox_is_ignored() {
        let alice = node().await;
        let inbox = advertised_inbox(&alice).await;
        let group = ChatId::random();

        alice
            .publish_body(inbox, invitation_to(group))
            .await
            .unwrap();

        assert!(!alice.subscribed_spaces().await.unwrap().contains(&group));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn group_invitation_in_a_group_chat_is_ignored() {
        let alice = node().await;
        let chat = alice.create_chat_group(BTreeMap::new()).await.unwrap();
        let group = ChatId::random();

        alice
            .publish_body(chat, invitation_to(group))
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
        let group = ChatId::random();

        alice
            .publish_body(inbox, invitation_to(group))
            .await
            .unwrap();

        assert!(!alice.subscribed_spaces().await.unwrap().contains(&group));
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
