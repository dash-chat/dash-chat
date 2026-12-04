//! Two contacts on the same Wi-Fi when its internet goes down. A contact's
//! relay address, recorded when it was added, must not keep the LAN address
//! mDNS finds from ever being used.
#![cfg(target_os = "linux")]

use std::time::Duration;

use ::patchbay::Device;
use dashchat_node::NodeConfig;
use dashchat_node::testing::*;
use p2panda::network::MdnsDiscoveryMode;

mod common;

mod patchbay;

use patchbay::{run_on, wait_for_message};

const DELIVERED_WITHIN: Duration = Duration::from_secs(30);

/// Alice and Bobbi add each other before mDNS has told either of them where
/// the other is on the LAN; then the mailbox goes away.
#[tokio::test]
#[ignore = "requires unprivileged user namespaces (set DASHCHAT_PATCHBAY_TESTS=1 to run)"]
async fn message_reaches_a_contact_on_the_lan_whose_relay_address_was_recorded_first()
-> anyhow::Result<()> {
    setup_tracing(&["dashchat=warn"], false);
    if std::env::var("DASHCHAT_PATCHBAY_TESTS").as_deref() != Ok("1") {
        eprintln!("skipping test: DASHCHAT_PATCHBAY_TESTS is not set to 1");
        return Ok(());
    }
    if let Err(err) = patchbay::userns_available() {
        eprintln!("skipping test: user namespaces unavailable: {err}");
        return Ok(());
    }
    let net = patchbay::Network::new().await?;
    let [city] = net.regions(["city"]).await?;
    let mailbox = net.mailbox_in(&city).await?;
    let venue = net.lan_in(&city, "venue").await?;
    let (alice, alice_phone) = net
        .node_on(&venue, "alice", &mailbox, mdns_config())
        .await?;
    let (bobbi, bobbi_phone) = net
        .node_on(&venue, "bobbi", &mailbox, mdns_config())
        .await?;
    for phone in [&alice_phone, &bobbi_phone] {
        block_multicast(phone).await?;
    }
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await?;
    let chat = alice.direct_chat_with(&bobbi).await;

    for phone in [&alice_phone, &bobbi_phone] {
        allow_multicast(phone).await?;
    }
    mailbox.unplug().await?;

    alice.send_message(chat, "over the lan", None, None).await?;
    wait_for_message(&bobbi, chat, "over the lan", DELIVERED_WITHIN).await
}

fn mdns_config() -> NodeConfig {
    let mut config = patchbay::lab_node_config();
    config.mdns_mode = MdnsDiscoveryMode::Active;
    config
}

async fn block_multicast(phone: &Device) -> anyhow::Result<()> {
    let dev = phone.default_iface().unwrap().name().to_string();
    let send_everything_through_band_1 = ["0"; 16].join(" ");
    for args in [
        format!(
            "qdisc add dev {dev} root handle 1: prio bands 2 priomap {send_everything_through_band_1}"
        ),
        format!("qdisc add dev {dev} parent 1:2 handle 20: netem loss 100%"),
        format!(
            "filter add dev {dev} parent 1: protocol ip u32 match ip dst 224.0.0.0/4 flowid 1:2"
        ),
    ] {
        run_on(phone, "tc", &args).await?;
    }
    Ok(())
}

async fn allow_multicast(phone: &Device) -> anyhow::Result<()> {
    let dev = phone.default_iface().unwrap().name().to_string();
    run_on(phone, "tc", &format!("qdisc del dev {dev} root")).await?;
    Ok(())
}
