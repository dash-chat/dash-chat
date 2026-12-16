use p2panda_core::Body;

use crate::node::streams::TopicOperation;
use crate::stores::{DirectChatId, GroupChatId, HeldTopic};
use crate::{ContactExchangeOp, ExchangeInbox, ScopedOp};

use super::*;

impl Node {
    /// Read `operation` as what its topic, its log and its author let it be.
    /// `None` for anything else, which is dropped.
    ///
    /// The body is already of the type its topic's stream carries. The type
    /// we hold the topic with picked that type when the stream was opened and
    /// never changes, so the two agree, and the row is read here only for
    /// the proven id it gives.
    pub(super) async fn classify(
        &self,
        operation: &TopicOperation,
    ) -> anyhow::Result<Option<ScopedOp>> {
        let Some(held) = self.local_store.held_topic(operation.topic()).await? else {
            return Ok(None);
        };
        Ok(match (held, operation) {
            (HeldTopic::DirectChat(space), TopicOperation::DirectChat(op)) => {
                Some(ScopedOp::DirectChat(space, op.message().clone()))
            }
            (HeldTopic::GroupChat(space), TopicOperation::GroupChat(op)) => {
                Some(ScopedOp::GroupChat(space, op.message().clone()))
            }
            (HeldTopic::DeviceGroup(_), TopicOperation::DeviceGroup(op)) => {
                let written_by_my_device = self
                    .is_device_group_member(op.topic(), op.author().into())
                    .await?;
                written_by_my_device.then(|| ScopedOp::DeviceGroup(op.message().clone()))
            }
            (HeldTopic::CodeInbox(inbox, side), TopicOperation::Inbox(op)) => {
                let inbox = ExchangeInbox::Code(inbox, side);
                let header = op.processed().header();
                self.classify_inbox(inbox, header, op.message()).await?
            }
            (HeldTopic::ReplyInbox(inbox, side), TopicOperation::Inbox(op)) => {
                let inbox = ExchangeInbox::Reply(inbox, side);
                let header = op.processed().header();
                self.classify_inbox(inbox, header, op.message()).await?
            }
            _ => None,
        })
    }

    /// Only my own devices write to my device group, and the space's
    /// membership is the authority on which devices are mine. An op from a
    /// non-member must never affect my state.
    async fn is_device_group_member(
        &self,
        device_group: TopicId,
        author: DeviceId,
    ) -> anyhow::Result<bool> {
        let members = self.space_members(device_group).await?;
        Ok(members.iter().any(|(member, _)| *member == author))
    }

    /// The log an inbox operation sits in says what it holds, and only what
    /// this device wrote or can open is in scope.
    async fn classify_inbox(
        &self,
        inbox: ExchangeInbox,
        header: &Header,
        sealed: &InboxPayload,
    ) -> anyhow::Result<Option<ScopedOp>> {
        let topic = *inbox.topic();
        let author = DeviceId::from(header.verifying_key);
        let log_id = header.extensions.log_id().into();
        if let Some(op) = self.open_preaccept(topic, author, log_id, sealed).await? {
            return Ok(Some(ScopedOp::Preaccept(op)));
        }
        let Some(message) = self.open_inbox(topic, header, sealed) else {
            return Ok(None);
        };
        let peer = self.sealed_peer(topic, author, sealed)?;
        Ok(Some(ScopedOp::ContactExchange(ContactExchangeOp {
            inbox,
            peer,
            sealed: sealed.clone(),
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

    /// Read the stored body of an operation in `topic`, as what the type we
    /// hold the topic with lets it carry.
    pub async fn decode_payload(&self, topic: TopicId, body: &Body) -> anyhow::Result<Payload> {
        let topic_type = self
            .local_store
            .topic_type(topic)
            .await?
            .ok_or_else(|| anyhow::anyhow!("reading from a topic we do not hold"))?;
        Ok(Payload::from_wire_bytes(topic_type, &body.to_bytes())?)
    }
}

#[cfg(test)]
mod tests {
    use crate::stores::{AcceptedContact, HeldTopic, SpaceType, TopicType};
    use crate::testing::*;
    use crate::*;
    use mailbox_client::backends::mem::MemMailbox;
    use std::collections::BTreeMap;

    async fn node() -> TestNode {
        TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), "alice").await
    }

    /// Alice's group with bobbi in it, where bobbi's device holds the group
    /// as `space_type`. Its stream then writes what that type carries, which is
    /// how a modified client writes a body the group does not carry.
    async fn group_with_a_member_holding_it_as(
        space_type: SpaceType,
    ) -> (TestNode, TestNode, ChatId) {
        let mailbox = MemMailbox::<crate::mailbox::MailboxOperation>::new();
        let alice = node().await.add_mailbox_client(mailbox.client()).await;
        let bobbi = node().await.add_mailbox_client(mailbox.client()).await;
        alice
            .behavior()
            .initiate_and_establish_contact(&bobbi)
            .await
            .unwrap();
        let group = alice.create_chat_group(BTreeMap::new()).await.unwrap();
        bobbi.join_space(group, space_type).await.unwrap();
        alice
            .add_group_member(group, *bobbi.device_id(), p2panda_auth::Access::write())
            .await
            .unwrap();
        (alice, bobbi, group)
    }

    /// Wait until `node` has stored the operation and has had time to
    /// process it.
    async fn received(node: &TestNode, header: &p2panda::operation::Header) {
        PollConfig::seconds(20)
            .wait_for(|| async {
                let stored = node.op_store.get_operation(&header.hash()).await.unwrap();
                stored
                    .map(|_| ())
                    .ok_or("the operation has not arrived yet")
            })
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }

    /// An invitation is a body only a direct chat carries, so one written
    /// into a group does not decode there and is not followed.
    #[tokio::test(flavor = "multi_thread")]
    async fn group_invitation_in_a_group_chat_is_ignored() {
        let (alice, bobbi, chat) = group_with_a_member_holding_it_as(SpaceType::DirectChat).await;
        let group = ChatId::random();

        let invitation = Payload::Chat(ChatPayload::JoinGroup {
            chat_id: group,
            add_member_operation_hash: p2panda::Hash::digest(b"none"),
        });
        let header = bobbi.publish(chat, invitation, None).await.unwrap();
        received(&alice, &header).await;

        assert!(!alice.subscribed_spaces().await.unwrap().contains(&group));
    }

    /// A device-group body written into a chat space, whose members are not
    /// my devices, does not decode there and must not touch my state, even
    /// though its author is a member of that chat.
    #[tokio::test(flavor = "multi_thread")]
    async fn device_group_ops_in_a_chat_are_ignored() {
        let (alice, bobbi, chat) = group_with_a_member_holding_it_as(SpaceType::DeviceGroup).await;

        let forged = DeviceGroupAction::SetProfile(Profile {
            name: "Forged".into(),
            surname: None,
            avatar: None,
            about: None,
        });
        let header = bobbi
            .publish(chat, Payload::DeviceGroup(forged), None)
            .await
            .unwrap();
        received(&alice, &header).await;

        assert_eq!(
            alice.my_profile().await.unwrap().unwrap().name.as_str(),
            "alice"
        );
    }

    /// What each topic type is for still gets through: the invitation in the direct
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
            bobbi.local_store.topic_type(group.into()).await.unwrap(),
            Some(TopicType::GroupChat)
        );
        let direct = bobbi.direct_chat_with(&alice).await;
        assert_eq!(
            bobbi.local_store.topic_type(direct.into()).await.unwrap(),
            Some(TopicType::DirectChat)
        );
    }

    /// The type a space was first subscribed with stands: an invitation that
    /// names our direct chat as a group does not turn it into one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_space_keeps_the_role_it_was_subscribed_with() {
        let alice = node().await;
        let (chat, _) = alice
            .create_and_register_space(SpaceType::DirectChat)
            .await
            .unwrap();

        let inviter = AcceptedContact::testing(alice.device_id());
        alice.join_chat_group(&inviter, chat).await.unwrap();

        assert_eq!(
            alice.local_store.topic_type(chat.into()).await.unwrap(),
            Some(TopicType::DirectChat)
        );
        assert!(!alice.get_groups().await.unwrap().contains(&chat));
    }

    /// In a direct chat, media is fetched for the accepted contact and for
    /// ourselves, and for nobody before acceptance.
    #[tokio::test(flavor = "multi_thread")]
    async fn attachments_are_fetched_for_the_accepted_contact_only() {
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
                .may_fetch_attachments(bobbi.device_id(), author, op)
                .await
                .unwrap()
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
