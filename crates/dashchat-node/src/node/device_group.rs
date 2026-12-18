#[cfg(test)]
mod tests {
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

    /// A device-group payload can not be published into a chat space, whose
    /// members are not my devices: the chat's stream does not carry it.
    #[tokio::test(flavor = "multi_thread")]
    async fn device_group_ops_are_refused_on_other_topics() {
        let alice = TestNode::new(NodeConfig::testing().no_p2p().no_blob_sync(), "alice").await;
        let chat_id = alice
            .create_chat_group(std::collections::BTreeMap::new())
            .await
            .unwrap();

        let published = alice
            .publish(
                chat_id,
                Payload::DeviceGroup(DeviceGroupPayload::SetProfile(forged_profile())),
                None,
            )
            .await;
        assert!(published.is_err());

        assert_eq!(
            alice.my_profile().await.unwrap().unwrap().name.as_str(),
            "alice"
        );
    }
}
