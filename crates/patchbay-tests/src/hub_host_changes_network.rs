//! A desktop hosting a local hub moves to another Wi-Fi. A phone that then
//! joins that Wi-Fi must find it through what it announces over mDNS.

use std::time::Duration;

use crate::utils::multicast::block_multicast;
use crate::utils::nodes;
use dashchat_node::NodeConfig;
use dashchat_node::testing::*;
use p2panda::network::MdnsDiscoveryMode;
use patchbay::{Device, Lab};
use tauri_app_lib::mailbox::server::host_local_mailbox;
use tauri_app_lib::mailbox::spawn_local_mailbox_mdns_discovery;

const REGISTERED_WITH_OWN_HUB_WITHIN: Duration = Duration::from_secs(15);
const CONTACTS_WITHIN: Duration = Duration::from_secs(30);

/// The phone hears mDNS but is never heard, so the desktop cannot be the one
/// that finds the other.
#[tokio::test]
async fn phone_becomes_a_contact_of_a_hub_host_that_moved_to_its_wifi() -> anyhow::Result<()> {
    setup_tracing(&["dashchat=warn", "p2panda_net::iroh_mdns=warn"], false);
    let lab = Lab::new().await?;

    let home = lab.add_router("home").build().await?;
    let desktop_device = lab.add_device("desktop").uplink(home.id()).build().await?;
    let desktop = desktop_device
        .spawn(move |_| TestNode::new(mdns_config(), "desktop"))?
        .await?;

    let hub_dir = tempfile::tempdir()?;
    let hub_db_path = hub_dir.path().join("mailbox.redb");
    let host = desktop.clone();
    let _hub_and_its_discovery = desktop_device
        .spawn(async move |_| {
            let registry = host.config.local_hub_registry.clone();
            let hub = host_local_mailbox(&host, registry, hub_db_path)
                .await
                .unwrap();
            let discovery = spawn_local_mailbox_mdns_discovery((*host).clone()).unwrap();
            (hub, discovery)
        })?
        .await?;
    wait_until_registered_with_own_hub_at_current_address(&desktop, &desktop_device).await?;

    let venue = lab.add_router("venue").build().await?;
    desktop_device
        .default_iface()
        .unwrap()
        .replug(venue.id())
        .await?;
    wait_until_registered_with_own_hub_at_current_address(&desktop, &desktop_device).await?;

    let phone_device = lab.add_device("phone").uplink(venue.id()).build().await?;
    block_multicast(&phone_device).await?;
    let phone = phone_device
        .spawn(move |_| TestNode::new(mdns_config(), "phone"))?
        .await?;

    tokio::time::timeout(
        CONTACTS_WITHIN,
        desktop.behavior().initiate_and_establish_contact(&phone),
    )
    .await?
}

async fn wait_until_registered_with_own_hub_at_current_address(
    desktop: &TestNode,
    desktop_device: &Device,
) -> anyhow::Result<()> {
    let address = desktop_device
        .ip()
        .expect("a lab device has an address")
        .to_string();
    PollConfig {
        poll_interval: Duration::from_millis(100),
        poll_timeout: REGISTERED_WITH_OWN_HUB_WITHIN,
    }
    .wait_for(|| async {
        let hubs = desktop.mailboxes.active_mailbox_ids().borrow().clone();
        for hub in hubs {
            let Some(tracked) = desktop.mailboxes.tracked_mailbox(&hub).await else {
                continue;
            };
            if tracked
                .client()
                .await
                .url()
                .is_some_and(|url| url.contains(&address))
            {
                return Ok(());
            }
        }
        Err("not registered yet")
    })
    .await
    .map_err(|e| anyhow::anyhow!("the desktop did not register with its own hub: {e:?}"))
}

fn mdns_config() -> NodeConfig {
    let mut config = nodes::config_fetching_blobs_as_the_app();
    config.mdns_mode = MdnsDiscoveryMode::Active;
    config
}
