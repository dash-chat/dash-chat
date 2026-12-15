#[cfg(test)]
mod tests {
    use crate::stores::{SpaceRole, TopicRole};
    use crate::testing::*;
    use crate::*;

    fn forged_profile() -> Profile {
        Profile {
            name: "Forged".into(),
            surname: None,
            avatar: None,
            about: None,
        }
    }

    /// A device-group payload published into a chat space (whose members are
    /// not my devices) must not touch my state, even when its author is a
    /// member of that chat.
    #[tokio::test(flavor = "multi_thread")]
    async fn device_group_ops_on_other_topics_are_ignored() {
        let alice = TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), "alice").await;
        let chat_id = alice
            .create_chat_group(std::collections::BTreeMap::new())
            .await
            .unwrap();

        let forged = Payload::DeviceGroup(DeviceGroupPayload::SetProfile(forged_profile()))
            .to_wire(TopicRole::Space(SpaceRole::DeviceGroup))
            .unwrap();
        alice.publish_body(chat_id, forged).await.unwrap();

        assert_eq!(
            alice.my_profile().await.unwrap().unwrap().name.as_str(),
            "alice"
        );
    }
}
