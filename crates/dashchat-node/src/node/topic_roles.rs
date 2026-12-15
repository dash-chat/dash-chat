use p2panda::streams::ProcessedOperation;
use p2panda_core::Body;

use crate::stores::{DirectChatId, GroupChatId, HeldInbox, HeldTopic};
use crate::{ContactExchangeOp, ScopedOp};

use super::*;

impl Node {
    /// Read `operation` as what the role we hold its topic with, its log and
    /// its author let it be. `None` for anything else, which is dropped.
    pub(super) async fn classify(
        &self,
        operation: &ProcessedOperation<WireBody>,
    ) -> anyhow::Result<Option<ScopedOp>> {
        let Some(held) = self.local_store.held_topic(operation.topic()).await? else {
            return Ok(None);
        };
        let body = operation.message();
        Ok(match held {
            HeldTopic::DirectChat(space) => {
                let action = body.decode().ok();
                action.map(|action| ScopedOp::DirectChat(space, action))
            }
            HeldTopic::GroupChat(space) => {
                let action = body.decode().ok();
                action.map(|action| ScopedOp::GroupChat(space, action))
            }
            HeldTopic::DeviceGroup(_) => self.classify_device_group(operation).await?,
            HeldTopic::Inbox(inbox) => self.classify_inbox(inbox, operation).await?,
        })
    }

    /// Only my own devices write to my device group, and the space's
    /// membership is the authority on which devices are mine. An op from a
    /// non-member must never affect my state.
    async fn classify_device_group(
        &self,
        operation: &ProcessedOperation<WireBody>,
    ) -> anyhow::Result<Option<ScopedOp>> {
        let author = DeviceId::from(operation.author());
        let members = self.space_members(operation.topic()).await?;
        if !members.iter().any(|(member, _)| *member == author) {
            return Ok(None);
        }
        Ok(operation.message().decode().ok().map(ScopedOp::DeviceGroup))
    }

    /// The log an inbox operation sits in says what it holds, and only what
    /// this device wrote or can open is in scope.
    async fn classify_inbox(
        &self,
        inbox: HeldInbox,
        operation: &ProcessedOperation<WireBody>,
    ) -> anyhow::Result<Option<ScopedOp>> {
        let Ok(sealed) = operation.message().decode::<InboxPayload>() else {
            return Ok(None);
        };
        let topic = operation.topic();
        let header = operation.processed().header();
        let author = DeviceId::from(operation.author());
        let log_id = header.extensions.log_id().into();
        if let Some(op) = self.open_preaccept(topic, author, log_id, &sealed).await? {
            return Ok(Some(ScopedOp::Preaccept(op)));
        }
        let Some(message) = self.open_inbox(topic, header, &sealed) else {
            return Ok(None);
        };
        let peer = self.sealed_peer(topic, author, &sealed)?;
        Ok(Some(ScopedOp::ContactExchange(ContactExchangeOp {
            inbox,
            peer,
            sealed,
            message,
        })))
    }

    /// `chat` as the group chat we hold it as. An error if we hold it as
    /// anything else or not at all.
    pub(crate) async fn held_group_chat(&self, chat: ChatId) -> anyhow::Result<GroupChatId> {
        match self.local_store.held_topic(chat.into()).await? {
            Some(HeldTopic::GroupChat(group)) => Ok(group),
            held => anyhow::bail!("{chat:?} is not a group chat we hold: {held:?}"),
        }
    }

    /// `chat` as the accepted direct chat we hold it as. An error if we hold
    /// it as anything else or not at all.
    pub(crate) async fn held_direct_chat(&self, chat: ChatId) -> anyhow::Result<DirectChatId> {
        match self.local_store.held_topic(chat.into()).await? {
            Some(HeldTopic::DirectChat(direct)) => Ok(direct),
            held => anyhow::bail!("{chat:?} is not a direct chat we hold: {held:?}"),
        }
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
    use crate::stores::{AcceptedContact, HeldTopic, SpaceRole, TopicRole};
    use crate::testing::*;
    use crate::*;
    use mailbox_client::backends::mem::MemMailbox;
    use std::collections::BTreeMap;

    async fn node() -> TestNode {
        TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), "alice").await
    }

    async fn advertised_inbox(node: &TestNode) -> InboxId {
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
        let inbox = InboxId::random();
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

        let inviter = AcceptedContact::testing(alice.device_id());
        alice.join_chat_group(&inviter, chat).await.unwrap();

        assert_eq!(
            alice.local_store.topic_role(chat.into()).await.unwrap(),
            Some(TopicRole::Space(SpaceRole::DirectChat))
        );
        assert!(!alice.get_groups().await.unwrap().contains(&chat));
    }

    /// In a direct chat, media is fetched for the accepted contact and for
    /// ourselves, and for nobody before acceptance.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_fetch_is_granted_to_the_accepted_contact_only() {
        let mailbox = MemMailbox::<crate::mailbox::MailboxOperation>::new();
        let alice = node().await.add_mailbox_client(mailbox.client()).await;
        let bobbi = node().await.add_mailbox_client(mailbox.client()).await;
        let carol = node().await;
        alice
            .behavior()
            .initiate_and_establish_contact(&bobbi)
            .await
            .unwrap();
        let direct = bobbi.direct_chat_with(&alice).await;
        let action = ChatAction::Message(ChatMessageContent::text_only("hi"));
        let Some(HeldTopic::DirectChat(space)) =
            bobbi.local_store.held_topic(direct.into()).await.unwrap()
        else {
            panic!("the direct chat is not held as one");
        };
        let in_space = ScopedOp::DirectChat(
            space,
            DirectChatAction::Accepted(AcceptedChatAction::Chat(action.clone())),
        );
        let before_acceptance = ScopedOp::Preaccept(PreacceptOp {
            chat_id: direct,
            peer: alice.device_id(),
            action,
        });

        let granted = async |author: DeviceId, op: &ScopedOp| {
            bobbi
                .projection
                .fetch_grant(bobbi.device_id(), author, op)
                .await
                .unwrap()
                .is_some()
        };
        assert!(granted(alice.device_id(), &in_space).await);
        assert!(granted(bobbi.device_id(), &in_space).await);
        assert!(!granted(carol.device_id(), &in_space).await);
        assert!(!granted(alice.device_id(), &before_acceptance).await);
        assert!(granted(bobbi.device_id(), &before_acceptance).await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn group_commands_refuse_a_chat_not_held_as_a_group() {
        let mailbox = MemMailbox::<crate::mailbox::MailboxOperation>::new();
        let alice = node().await.add_mailbox_client(mailbox.client()).await;
        let bobbi = node().await.add_mailbox_client(mailbox.client()).await;
        alice
            .behavior()
            .initiate_and_establish_contact(&bobbi)
            .await
            .unwrap();
        let direct = alice.direct_chat_with(&bobbi).await;
        let group = alice.create_chat_group(BTreeMap::new()).await.unwrap();
        let carol = *node().await.device_id();

        assert!(alice.held_direct_chat(direct).await.is_ok());
        assert!(alice.held_group_chat(group).await.is_ok());
        assert!(alice.held_group_chat(direct).await.is_err());
        assert!(alice.held_direct_chat(group).await.is_err());
        assert!(alice.held_group_chat(ChatId::random()).await.is_err());

        let members = alice.get_group_members(direct).await.unwrap();
        assert!(
            alice
                .add_group_member(direct, carol, p2panda_auth::Access::write())
                .await
                .is_err()
        );
        assert!(
            alice
                .promote_group_member_to_admin(direct, *bobbi.device_id())
                .await
                .is_err()
        );
        assert!(
            alice
                .remove_group_member(direct, *bobbi.device_id())
                .await
                .is_err()
        );
        assert!(
            alice
                .set_group_info(
                    direct,
                    GroupInfo {
                        name: "g".to_string().into(),
                        description: None,
                        image: None,
                    }
                )
                .await
                .is_err()
        );
        assert_eq!(alice.get_group_members(direct).await.unwrap(), members);
    }
}
