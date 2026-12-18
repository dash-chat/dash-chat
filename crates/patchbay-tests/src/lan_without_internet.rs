//! Phones on one Wi-Fi that has no internet, so everything travels over the
//! LAN, straight between two phones.
//! Every scenario runs once per kind of Wi-Fi and must hold on all of them.

use std::time::{Duration, Instant};

use crate::utils::nodes;
use crate::utils::wifi::{Wifi, on_wifi};
use dashchat_node::NodeConfig;
use dashchat_node::testing::*;
use p2panda::network::MdnsDiscoveryMode;
use patchbay::{Lab, Router};

const DELIVERED_WITHIN: Duration = Duration::from_secs(10);
/// How long the app gives a photo to load before showing it as failed.
const PHOTO_LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const PHOTO_BYTES: usize = 1024 * 1024;

#[tokio::test]
async fn two_phones_become_contacts_and_chat_on_a_reliable_wifi() -> anyhow::Result<()> {
    two_phones_become_contacts_and_chat(Wifi::Reliable).await
}

#[tokio::test]
async fn two_phones_become_contacts_and_chat_on_a_good_wifi() -> anyhow::Result<()> {
    two_phones_become_contacts_and_chat(Wifi::Good).await
}

#[tokio::test]
async fn two_phones_become_contacts_and_chat_on_a_congested_wifi() -> anyhow::Result<()> {
    two_phones_become_contacts_and_chat(Wifi::Congested).await
}

#[tokio::test]
async fn two_phones_become_contacts_and_chat_at_the_edge_of_range() -> anyhow::Result<()> {
    two_phones_become_contacts_and_chat(Wifi::EdgeOfRange).await
}

#[tokio::test]
async fn a_photo_reaches_the_other_phone_on_a_reliable_wifi() -> anyhow::Result<()> {
    a_photo_reaches_the_other_phone(Wifi::Reliable).await
}

#[tokio::test]
async fn a_photo_reaches_the_other_phone_on_a_good_wifi() -> anyhow::Result<()> {
    a_photo_reaches_the_other_phone(Wifi::Good).await
}

#[tokio::test]
async fn a_photo_reaches_the_other_phone_on_a_congested_wifi() -> anyhow::Result<()> {
    a_photo_reaches_the_other_phone(Wifi::Congested).await
}

#[tokio::test]
async fn a_photo_reaches_the_other_phone_at_the_edge_of_range() -> anyhow::Result<()> {
    a_photo_reaches_the_other_phone(Wifi::EdgeOfRange).await
}

async fn two_phones_become_contacts_and_chat(wifi: Wifi) -> anyhow::Result<()> {
    let (_lab, alice, bobbi) = wifi_network_with_two_phones(wifi).await?;

    let asked = Instant::now();
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await?;
    eprintln!("{wifi:?}: contacts after {:?}", asked.elapsed());
    let chat = alice.direct_chat_with(&bobbi).await;

    for round in 0..5 {
        for (sender, receiver) in [(&alice, &bobbi), (&bobbi, &alice)] {
            let text = format!("round {round} from {sender:?}");
            let sent = Instant::now();
            sender
                .domain_api()
                .chats(chat)
                .messages()
                .create(text.as_str(), None, None)
                .await?;
            receiver
                .wait_for_message(chat, &text, DELIVERED_WITHIN)
                .await?;
            eprintln!("{wifi:?}: {text:?} delivered after {:?}", sent.elapsed());
        }
    }
    Ok(())
}

async fn a_photo_reaches_the_other_phone(wifi: Wifi) -> anyhow::Result<()> {
    let (_lab, alice, bobbi) = wifi_network_with_two_contacts(wifi).await?;
    let chat = alice.direct_chat_with(&bobbi).await;

    let sent = Instant::now();
    alice
        .domain_api()
        .chats(chat)
        .messages()
        .create("look at this", Some(media::photo(PHOTO_BYTES)), None)
        .await?;
    let photo = media::photo_hash(&media::sent_media(&alice, chat).await);
    media::wait_for_photo_message(&bobbi, chat).await;
    let loaded = bobbi
        .load_blob(&photo.to_string(), Some(PHOTO_LOAD_TIMEOUT))
        .await?;
    eprintln!("{wifi:?}: photo loaded after {:?}", sent.elapsed());
    assert_eq!(loaded.len(), PHOTO_BYTES);
    Ok(())
}

async fn wifi_network_with_two_contacts(wifi: Wifi) -> anyhow::Result<(Lab, TestNode, TestNode)> {
    let (lab, alice, bobbi) = wifi_network_with_two_phones(wifi).await?;
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await?;
    Ok((lab, alice, bobbi))
}

/// The network lasts as long as the `Lab`.
async fn wifi_network_with_two_phones(wifi: Wifi) -> anyhow::Result<(Lab, TestNode, TestNode)> {
    setup_tracing(&["dashchat=warn"], false);
    let lab = Lab::new().await?;
    let lan = lab.add_router("lan").build().await?;
    let alice = phone(&lab, &lan, "alice", wifi).await?;
    let bobbi = phone(&lab, &lan, "bobbi", wifi).await?;
    Ok((lab, alice, bobbi))
}

async fn phone(
    lab: &Lab,
    lan: &Router,
    name: &'static str,
    wifi: Wifi,
) -> anyhow::Result<TestNode> {
    let phone = lab
        .add_device(name)
        .uplink(on_wifi(lan, wifi))
        .build()
        .await?;
    Ok(phone
        .spawn(move |_| TestNode::new(mdns_config(), name))?
        .await?)
}

fn mdns_config() -> NodeConfig {
    let mut config = nodes::config_fetching_blobs_as_the_app();
    config.mdns_mode = MdnsDiscoveryMode::Active;
    config
}
