use dashchat_node::mailbox::MailboxOperation;
use dashchat_node::testing::TestNode;
use mailbox_client::backends::toy::ToyMailboxClient;

/// Registers `mailbox` on `node` the way the app registers the cloud mailbox.
pub async fn add_mailbox(node: TestNode, mailbox: mailbox_server::test_utils::StandaloneMailbox) {
    node.insert_peer_addr(mailbox.endpoint_addr.clone())
        .await
        .unwrap();
    let client = ToyMailboxClient::<MailboxOperation>::new(
        mailbox.id,
        &mailbox.url,
        node.endpoint_id(),
        node.unfetched_blob_tracker(),
        node.mailboxes.upload_tracker(),
        node.http_client(),
    )
    .with_blob_reader(node.blob_reader())
    .with_blob_pusher(node.blob_pusher().await);
    node.add_mailbox_client(client).await;
}

pub fn config_fetching_blobs_as_the_app() -> dashchat_node::NodeConfig {
    let mut config = dashchat_node::NodeConfig::testing();
    // The test settings give a fetch 3 s, which carries next to nothing over a
    // slow link.
    config.blob_fetch = dashchat_utils::FetchConfig::default();
    config
}
