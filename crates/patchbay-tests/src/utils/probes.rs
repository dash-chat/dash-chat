//! What one lab device can reach of another, for the tests of the networks
//! themselves.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::time::Duration;

use patchbay::Device;
use tokio::net::{TcpListener, TcpStream, UdpSocket};

use crate::utils::multicast::run_on;

const PORT: u16 = 7000;
const UNREACHABLE_AFTER: Duration = Duration::from_secs(2);
const MULTICAST_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MULTICAST_GROUP_V6: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);

fn address_of(device: &Device) -> SocketAddr {
    SocketAddrV4::new(device.ip().expect("a lab device has an address"), PORT).into()
}

pub async fn listen_on(device: &Device) -> anyhow::Result<tokio::task::JoinHandle<()>> {
    let address = address_of(device);
    let listener = device.spawn(move |_| TcpListener::bind(address))?.await??;
    Ok(device.spawn(async move |_| while listener.accept().await.is_ok() {})?)
}

pub async fn connects(from: &Device, to: &Device) -> anyhow::Result<bool> {
    let address = address_of(to);
    Ok(from
        .spawn(async move |_| {
            tokio::time::timeout(UNREACHABLE_AFTER, TcpStream::connect(address))
                .await
                .is_ok_and(|connected| connected.is_ok())
        })?
        .await?)
}

pub async fn reaches(from: &Device, to: &Device) -> anyhow::Result<bool> {
    let listening = listen_on(to).await?;
    let connected = connects(from, to).await?;
    listening.abort();
    Ok(connected)
}

/// Over IPv4 or over IPv6: lab devices have a link-local address of each.
pub async fn hears_multicast_from(listener: &Device, speaker: &Device) -> anyhow::Result<bool> {
    Ok(hears_multicast_v4_from(listener, speaker).await?
        || hears_multicast_v6_from(listener, speaker).await?)
}

async fn hears_multicast_v4_from(listener: &Device, speaker: &Device) -> anyhow::Result<bool> {
    let listener_ip = listener.ip().expect("a lab device has an address");
    let socket = listener
        .spawn(async move |_| {
            let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).await?;
            socket.join_multicast_v4(MULTICAST_GROUP, listener_ip)?;
            anyhow::Ok(socket)
        })?
        .await??;
    let hearing = listener.spawn(async move |_| hears_within_the_deadline(socket).await)?;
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

async fn hears_multicast_v6_from(listener: &Device, speaker: &Device) -> anyhow::Result<bool> {
    let listener_interface = interface_index(listener).await?;
    let socket = listener
        .spawn(async move |_| {
            let socket = UdpSocket::bind((Ipv6Addr::UNSPECIFIED, PORT)).await?;
            socket.join_multicast_v6(&MULTICAST_GROUP_V6, listener_interface)?;
            anyhow::Ok(socket)
        })?
        .await??;
    let hearing = listener.spawn(async move |_| hears_within_the_deadline(socket).await)?;
    let speaker_interface = interface_index(speaker).await?;
    speaker
        .spawn(async move |_| {
            let socket = UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0)).await?;
            let group = SocketAddrV6::new(MULTICAST_GROUP_V6, PORT, 0, speaker_interface);
            socket.send_to(b"hello", group).await?;
            anyhow::Ok(())
        })?
        .await??;
    Ok(hearing.await?)
}

async fn hears_within_the_deadline(socket: UdpSocket) -> bool {
    tokio::time::timeout(UNREACHABLE_AFTER, socket.recv_from(&mut [0; 8]))
        .await
        .is_ok_and(|received| received.is_ok())
}

/// IPv6 multicast is sent and joined by interface, not by address.
async fn interface_index(device: &Device) -> anyhow::Result<u32> {
    let name = device.default_iface().unwrap().name().to_string();
    let link = run_on(device, "ip", &format!("-o link show dev {name}")).await?;
    let index = link
        .split(':')
        .next()
        .ok_or_else(|| anyhow::anyhow!("no interface index in {link:?}"))?;
    Ok(index.parse()?)
}
