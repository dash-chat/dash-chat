//! A photo reaching its receiver when the path between the two phones is far
//! slower than either phone's path to the mailbox, as between two continents
//! over a relay (field reports DASH-CHAT-7J and DASH-CHAT-7K).

use std::time::{Duration, Instant};

use crate::common::{self, media};
use dashchat_node::testing::*;
use mailbox_server::test_utils::{StandaloneMailbox, spawn_standalone_mailbox_on};
use patchbay::{Device, Lab, Region, RegionLink};

const PHOTO_BYTES: usize = 4 * 1024 * 1024;
/// The photo is on the mailbox about 4 s after it is sent.
const SENDER_TO_MAILBOX_MBIT: u32 = 8;
/// Straight from the sender, the photo takes over 30 s.
const SENDER_TO_RECEIVER_MBIT: u32 = 1;
/// How long the app gives a photo to load before showing it as failed.
const PHOTO_LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const SHOWN_AFTER_LANDING: Duration = Duration::from_secs(5);

/// The receiver asks for the photo before it is on the mailbox, so the
/// download falls through to the sender, over the slow path. The photo lands
/// on the mailbox moments later; the receiver has it soon after that.
#[tokio::test]
async fn photo_arrives_once_it_is_on_the_mailbox_though_the_sender_is_far() -> anyhow::Result<()> {
    let (_lab, mailbox_server, mailbox, alice, bobbi) =
        two_phones_far_apart_sharing_a_mailbox().await?;
    introduce_peers([&alice, &bobbi]).await?;
    alice
        .behavior()
        .initiate_and_establish_contact(&bobbi)
        .await?;
    let chat = alice.direct_chat_with(&bobbi);

    let sent = Instant::now();
    alice
        .send_message(chat, "look at this", Some(media::photo(PHOTO_BYTES)), None)
        .await?;
    let photo = media::photo_hash(&media::sent_media(&alice, chat).await);
    let watched = mailbox.clone();
    let landed = mailbox_server.spawn(async move |_| watched.when_it_holds(photo).await)?;
    media::wait_for_photo_message(&bobbi, chat).await;
    let asked_after = sent.elapsed();
    let loaded = bobbi
        .load_blob(&photo.to_string(), Some(PHOTO_LOAD_TIMEOUT))
        .await;
    let load_ended_after = sent.elapsed();
    let landed_after = landed.await? - sent;

    assert!(
        loaded.is_ok() && load_ended_after < landed_after + SHOWN_AFTER_LANDING,
        "asked {asked_after:?} after sending, on the mailbox after {landed_after:?}, \
         load ended after {load_ended_after:?}: {:?}",
        loaded.map(|bytes| bytes.len())
    );
    Ok(())
}

/// The network lasts as long as the `Lab`.
async fn two_phones_far_apart_sharing_a_mailbox()
-> anyhow::Result<(Lab, Device, StandaloneMailbox, TestNode, TestNode)> {
    setup_tracing(&["dashchat=warn"], false);
    let lab = Lab::new().await?;
    // patchbay names the link between two regions after both, and Linux caps
    // interface names at 15 characters, so region names must stay short.
    let far = lab.add_region("far").await?;
    let near = lab.add_region("near").await?;
    let cloud = lab.add_region("dc").await?;
    lab.link_regions(&far, &cloud, rate_mbit(SENDER_TO_MAILBOX_MBIT))
        .await?;
    lab.link_regions(&far, &near, rate_mbit(SENDER_TO_RECEIVER_MBIT))
        .await?;
    lab.link_regions(&near, &cloud, RegionLink::good(1)).await?;
    let server = device_in(&lab, &cloud, "mailbox").await?;
    let server_ip = server.ip().expect("a lab device has an address");
    let mailbox = server
        .spawn(move |_| spawn_standalone_mailbox_on(server_ip.into()))?
        .await?;
    let alice = node_in(&lab, &far, "alice", &mailbox).await?;
    let bobbi = node_in(&lab, &near, "bobbi", &mailbox).await?;
    Ok((lab, server, mailbox, alice, bobbi))
}

fn rate_mbit(rate_mbit: u32) -> RegionLink {
    RegionLink {
        rate_mbit,
        ..RegionLink::good(1)
    }
}

async fn device_in(lab: &Lab, region: &Region, name: &str) -> anyhow::Result<Device> {
    let router = lab
        .add_router(&format!("{name}-net"))
        .region(region)
        .build()
        .await?;
    lab.add_device(name).uplink(router.id()).build().await
}

async fn node_in(
    lab: &Lab,
    region: &Region,
    name: &'static str,
    mailbox: &StandaloneMailbox,
) -> anyhow::Result<TestNode> {
    let device = device_in(lab, region, name).await?;
    let node = device
        .spawn(move |_| TestNode::new(common::config_fetching_blobs_as_the_app(), name))?
        .await?;
    let (connecting, mailbox) = (node.clone(), mailbox.clone());
    device
        .spawn(async move |_| common::connect_to_mailbox(&connecting, &mailbox).await)?
        .await?;
    Ok(node)
}
