//! What each kind of Wi-Fi does to a device's link, and what blocking
//! multicast lets through.
#![cfg(target_os = "linux")]

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use patchbay::{Device, Lab, Router};
use patchbay_utils::{allow_multicast, block_multicast, on_wifi, Wifi};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

#[ctor::ctor(unsafe)]
fn enter_user_namespace() {
    patchbay_utils::enter_user_namespace();
}

const PORT: u16 = 7000;
const UNREACHABLE_AFTER: Duration = Duration::from_secs(2);
const MULTICAST_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

#[tokio::test]
async fn each_kind_of_wifi_is_slower_than_the_one_before() -> anyhow::Result<()> {
    let lab = Lab::new().await?;
    let reliable = round_trip_on(&lab, "reliable", Wifi::Reliable).await?;
    let good = round_trip_on(&lab, "good", Wifi::Good).await?;
    let congested = round_trip_on(&lab, "congested", Wifi::Congested).await?;

    assert!(
        good > reliable + Duration::from_millis(10) && congested > good + Duration::from_millis(50),
        "reliable {reliable:?}, good {good:?}, congested {congested:?}"
    );
    Ok(())
}

#[tokio::test]
async fn the_edge_of_range_is_slower_than_a_good_wifi() -> anyhow::Result<()> {
    let lab = Lab::new().await?;
    let good = round_trip_on(&lab, "good", Wifi::Good).await?;
    let edge_of_range = round_trip_on(&lab, "edge", Wifi::EdgeOfRange).await?;

    assert!(
        edge_of_range > good + Duration::from_millis(50),
        "good {good:?}, edge of range {edge_of_range:?}"
    );
    Ok(())
}

#[tokio::test]
async fn multicast_reaches_the_devices_on_the_same_network_only() -> anyhow::Result<()> {
    let lab = Lab::new().await?;
    let lan = lab.add_router("lan").build().await?;
    let other = lab.add_router("other").build().await?;
    let alice = device_on(&lab, &lan, "alice").await?;
    let bobbi = device_on(&lab, &lan, "bobbi").await?;
    let carol = device_on(&lab, &other, "carol").await?;

    assert!(hears_multicast_from(&bobbi, &alice).await?);
    assert!(!hears_multicast_from(&carol, &alice).await?);
    Ok(())
}

#[tokio::test]
async fn blocking_multicast_leaves_everything_else_through() -> anyhow::Result<()> {
    let lab = Lab::new().await?;
    let lan = lab.add_router("lan").build().await?;
    let alice = device_on(&lab, &lan, "alice").await?;
    let bobbi = device_on(&lab, &lan, "bobbi").await?;

    block_multicast(&alice).await?;
    assert!(!hears_multicast_from(&bobbi, &alice).await?);
    assert!(reaches(&alice, &bobbi).await?);

    allow_multicast(&alice).await?;
    assert!(hears_multicast_from(&bobbi, &alice).await?);
    Ok(())
}

async fn device_on(lab: &Lab, network: &Router, name: &str) -> anyhow::Result<Device> {
    lab.add_device(name).uplink(network.id()).build().await
}

fn address_of(device: &Device) -> SocketAddr {
    SocketAddrV4::new(device.ip().expect("a lab device has an address"), PORT).into()
}

async fn listen_on(device: &Device) -> anyhow::Result<tokio::task::JoinHandle<()>> {
    let address = address_of(device);
    let listener = device.spawn(move |_| TcpListener::bind(address))?.await??;
    Ok(device.spawn(async move |_| while listener.accept().await.is_ok() {})?)
}

async fn connects(from: &Device, to: &Device) -> anyhow::Result<bool> {
    let address = address_of(to);
    Ok(from
        .spawn(async move |_| {
            tokio::time::timeout(UNREACHABLE_AFTER, TcpStream::connect(address))
                .await
                .is_ok_and(|connected| connected.is_ok())
        })?
        .await?)
}

async fn reaches(from: &Device, to: &Device) -> anyhow::Result<bool> {
    let listening = listen_on(to).await?;
    let connected = connects(from, to).await?;
    listening.abort();
    Ok(connected)
}

/// Between two devices on a network of their own, both on `wifi`: the quickest
/// of a few connections, so the ones that lost a packet on the way do not
/// count.
async fn round_trip_on(lab: &Lab, name: &str, wifi: Wifi) -> anyhow::Result<Duration> {
    let lan = lab.add_router(name).build().await?;
    let alice = lab
        .add_device(&format!("{name}-alice"))
        .uplink(on_wifi(&lan, wifi))
        .build()
        .await?;
    let bobbi = lab
        .add_device(&format!("{name}-bobbi"))
        .uplink(on_wifi(&lan, wifi))
        .build()
        .await?;
    let listening = listen_on(&bobbi).await?;
    let mut quickest = None;
    for _ in 0..10 {
        let asked = Instant::now();
        if connects(&alice, &bobbi).await? {
            let took = asked.elapsed();
            quickest = Some(quickest.map_or(took, |quickest: Duration| quickest.min(took)));
        }
    }
    listening.abort();
    quickest.ok_or_else(|| anyhow::anyhow!("unreachable"))
}

async fn hears_multicast_from(listener: &Device, speaker: &Device) -> anyhow::Result<bool> {
    let listener_ip = listener.ip().expect("a lab device has an address");
    let socket = listener
        .spawn(async move |_| {
            let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).await?;
            socket.join_multicast_v4(MULTICAST_GROUP, listener_ip)?;
            anyhow::Ok(socket)
        })?
        .await??;
    let hearing = listener.spawn(async move |_| {
        tokio::time::timeout(UNREACHABLE_AFTER, socket.recv_from(&mut [0; 8]))
            .await
            .is_ok_and(|received| received.is_ok())
    })?;
    let speaker_ip = speaker.ip().expect("a lab device has an address");
    speaker
        .spawn(async move |_| {
            let socket = UdpSocket::bind((speaker_ip, 0)).await?;
            socket.send_to(b"hello", (MULTICAST_GROUP, PORT)).await?;
            anyhow::Ok(())
        })?
        .await??;
    Ok(hearing.await?)
}
