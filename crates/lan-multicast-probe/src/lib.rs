//! Whether this device's mDNS multicast can reach the LAN. macOS and iOS refuse
//! it to an app without Local Network access (TN3179), and so do VPN kill
//! switches, while mDNS libraries only log the error.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use serde::Serialize;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tokio_util::task::AbortOnDropHandle;

const PROBE_INTERVAL: Duration = Duration::from_secs(3);

/// More than one, so a refusal during a network change raises no alarm.
const REFUSED_ROUNDS_BEFORE_BLOCKED: u32 = 2;

const MDNS_V4: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);

const EMPTY_DNS_HEADER: [u8; 12] = [0; 12];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LanBlocked {
    HostUnreachable,
    NetworkUnreachable,
    PermissionDenied,
}

pub struct LanMulticastProbe {
    blocked: watch::Receiver<Option<LanBlocked>>,
    _task: AbortOnDropHandle<()>,
}

impl LanMulticastProbe {
    pub fn spawn() -> Self {
        let (blocked_tx, blocked) = watch::channel(None);
        Self {
            blocked,
            _task: AbortOnDropHandle::new(tokio::spawn(probe_forever(blocked_tx))),
        }
    }

    pub fn blocked(&self) -> watch::Receiver<Option<LanBlocked>> {
        self.blocked.clone()
    }
}

async fn probe_forever(blocked_tx: watch::Sender<Option<LanBlocked>>) {
    let mut refused_rounds = 0;
    let mut latest_blocked = None;
    loop {
        match probe_every_lan().await {
            Ok(Some(blocked)) => {
                refused_rounds += 1;
                latest_blocked = Some(blocked);
            }
            Ok(None) => refused_rounds = 0,
            Err(_) => {}
        }
        let blocked = if refused_rounds >= REFUSED_ROUNDS_BEFORE_BLOCKED {
            latest_blocked
        } else {
            None
        };
        if *blocked_tx.borrow() != blocked {
            log_change(blocked);
            blocked_tx.send_replace(blocked);
        }
        tokio::time::sleep(PROBE_INTERVAL).await;
    }
}

async fn probe_every_lan() -> io::Result<Option<LanBlocked>> {
    let loopback = loopback_addresses();
    let mut probes = Vec::new();
    for lan in local_hub_discovery::multicast_interfaces_v4() {
        if !loopback.contains(&IpAddr::V4(lan)) {
            probes.push(multicast_blocked(lan).await);
        }
    }
    every_lan_refused(probes)
}

/// Every address on a loopback interface, including aliases like 10.10.10.1
/// on lo0 that aren't loopback addresses themselves.
fn loopback_addresses() -> HashSet<IpAddr> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let loopback_names: HashSet<&str> = interfaces
        .iter()
        .filter(|interface| interface.is_loopback())
        .map(|interface| interface.name.as_str())
        .collect();
    interfaces
        .iter()
        .filter(|interface| loopback_names.contains(interface.name.as_str()))
        .map(|interface| interface.ip())
        .collect()
}

fn every_lan_refused(
    probes: Vec<io::Result<Option<LanBlocked>>>,
) -> io::Result<Option<LanBlocked>> {
    if probes.is_empty() || probes.iter().any(|probe| matches!(probe, Ok(None))) {
        return Ok(None);
    }
    let blocked_lans = probes.into_iter().collect::<io::Result<Vec<_>>>()?;
    Ok(blocked_lans.into_iter().flatten().next())
}

async fn multicast_blocked(interface: Ipv4Addr) -> io::Result<Option<LanBlocked>> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_multicast_if_v4(&interface)?;
    // Kill switches only refuse packets that would leave the device, so TTL 0
    // can't tell; TTL 1 keeps the probe on the LAN.
    socket.set_multicast_ttl_v4(1)?;
    socket.set_multicast_loop_v4(false)?;
    socket.set_nonblocking(true)?;
    let socket = UdpSocket::from_std(socket.into())?;
    let err = match socket.send_to(&EMPTY_DNS_HEADER, MDNS_V4).await {
        Ok(_) => return Ok(None),
        Err(err) => err,
    };
    // Local Network privacy and reject routes answer EHOSTUNREACH, kill
    // switches ENETUNREACH, firewalls EPERM. Other errors, like ENOBUFS, say
    // nothing about the LAN.
    let blocked = match err.kind() {
        io::ErrorKind::HostUnreachable => LanBlocked::HostUnreachable,
        io::ErrorKind::NetworkUnreachable => LanBlocked::NetworkUnreachable,
        io::ErrorKind::PermissionDenied => LanBlocked::PermissionDenied,
        _ => {
            log::debug!("multicast probe failed on {interface}: {err}");
            return Err(err);
        }
    };
    log::debug!("multicast refused on {interface}: {err}");
    Ok(Some(blocked))
}

fn log_change(blocked: Option<LanBlocked>) {
    match blocked {
        Some(blocked) => {
            log::warn!("mDNS can't reach the LAN: multicast is refused ({blocked:?})")
        }
        None => log::info!("mDNS reaches the LAN again"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused_by_unreachable_network() -> io::Result<Option<LanBlocked>> {
        Ok(Some(LanBlocked::NetworkUnreachable))
    }

    fn probe_not_set_up() -> io::Result<Option<LanBlocked>> {
        Err(io::Error::from(io::ErrorKind::OutOfMemory))
    }

    #[test]
    fn a_device_with_no_lan_is_offline_not_blocked() {
        assert_eq!(every_lan_refused(vec![]).ok(), Some(None));
    }

    #[test]
    fn one_lan_that_takes_multicast_is_enough() {
        assert_eq!(
            every_lan_refused(vec![refused_by_unreachable_network(), Ok(None)]).ok(),
            Some(None)
        );
    }

    #[test]
    fn every_lan_refusing_multicast_is_a_refusal_with_its_cause() {
        assert_eq!(
            every_lan_refused(vec![
                refused_by_unreachable_network(),
                refused_by_unreachable_network()
            ])
            .ok(),
            Some(Some(LanBlocked::NetworkUnreachable))
        );
    }

    #[test]
    fn a_probe_that_could_not_be_set_up_says_nothing() {
        assert!(
            every_lan_refused(vec![refused_by_unreachable_network(), probe_not_set_up()]).is_err()
        );
    }
}
