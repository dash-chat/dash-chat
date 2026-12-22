//! Two contacts on the same Wi-Fi when its internet goes down. A contact's
//! relay address, recorded when it was added, must not keep the LAN address
//! mDNS finds from ever being used.

use std::time::Duration;

use crate::utils::multicast::{allow_multicast, block_multicast};
use crate::utils::nodes;
use dashchat_node::NodeConfig;
use dashchat_node::testing::*;
use mailbox_server::test_utils::{StandaloneMailbox, spawn_standalone_mailbox_on};
use p2panda::network::MdnsDiscoveryMode;
use patchbay::{Device, Lab};

const DELIVERED_WITHIN: Duration = Duration::from_secs(30);

/// Alice and Bobbi add each other before mDNS has told either of them where
/// the other is on the LAN; then the mailbox goes away.
#[tokio::test]
async fn message_reaches_a_contact_on_the_lan_whose_relay_address_was_recorded_first()
-> anyhow::Result<()> {
    let (_lab, mailbox_server, _mailbox, (alice, alice_phone), (bobbi, bobbi_phone)) =
        lan_with_a_mailbox_and_two_phones().await?;
    tracing::info!("STEP lab ready, blocking multicast");
    for phone in [&alice_phone, &bobbi_phone] {
        block_multicast(phone).await?;
    }
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await?;
    let chat = alice.direct_chat_with(&bobbi).await;
    tracing::info!("STEP contact established, allowing multicast");

    for phone in [&alice_phone, &bobbi_phone] {
        allow_multicast(phone).await?;
    }
    tracing::info!("STEP multicast allowed, unplugging mailbox");
    mailbox_server.default_iface().unwrap().link_down().await?;
    tracing::info!("STEP mailbox unplugged, sending");

    alice.send_message(chat, "over the lan", None, None).await?;
    tracing::info!("STEP sent, waiting for delivery");
    bobbi
        .wait_for_message(chat, "over the lan", DELIVERED_WITHIN)
        .await
}

/// The network lasts as long as the `Lab`.
async fn lan_with_a_mailbox_and_two_phones() -> anyhow::Result<(
    Lab,
    Device,
    StandaloneMailbox,
    (TestNode, Device),
    (TestNode, Device),
)> {
    setup_tracing(
        &[
            "dashchat=debug",
            "p2panda=debug",
            "p2panda_net=debug",
            "p2panda_discovery=debug",
            "iroh=debug",
            "patchbay_tests=info",
        ],
        true,
    );
    let lab = Lab::new().await?;
    let lan = lab.add_router("lan").build().await?;
    let server = lab.add_device("mailbox").uplink(lan.id()).build().await?;
    let server_ip = server.ip().expect("a lab device has an address");
    let mailbox = server
        .spawn(move |_| spawn_standalone_mailbox_on(server_ip.into()))?
        .await?;
    let alice_phone = lab.add_device("alice").uplink(lan.id()).build().await?;
    let bobbi_phone = lab.add_device("bobbi").uplink(lan.id()).build().await?;
    let alice = alice_phone
        .spawn(move |_| TestNode::new(mdns_config(), "alice"))?
        .await?;
    let bobbi = bobbi_phone
        .spawn(move |_| TestNode::new(mdns_config(), "bobbi"))?
        .await?;
    let adding = nodes::add_mailbox(alice.clone(), mailbox.clone());
    alice_phone.spawn(move |_| adding)?.await?;
    let adding = nodes::add_mailbox(bobbi.clone(), mailbox.clone());
    bobbi_phone.spawn(move |_| adding)?.await?;
    Ok((
        lab,
        server,
        mailbox,
        (alice, alice_phone),
        (bobbi, bobbi_phone),
    ))
}

fn mdns_config() -> NodeConfig {
    let mut config = nodes::config_fetching_blobs_as_the_app();
    config.mdns_mode = MdnsDiscoveryMode::Active;
    config
}
