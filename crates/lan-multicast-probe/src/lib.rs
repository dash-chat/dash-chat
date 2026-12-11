//! Whether this device's mDNS multicast can reach the LAN. macOS and iOS refuse
//! it to an app without Local Network access (TN3179), and so do VPN kill
//! switches, while mDNS libraries only log the error.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use if_addrs::Interface;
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

const ON_PHONE: bool = cfg!(any(target_os = "android", target_os = "ios"));

const WIFI_AND_ETHERNET_PREFIXES: [&str; 6] = ["wlan", "swlan", "ap", "eth", "en", "bridge"];

const TUNNEL_PREFIXES: [&str; 6] = ["tun", "utun", "wg", "tap", "ppp", "ipsec"];

/// Ordered by precedence, for when interfaces refuse multicast for different
/// reasons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum LanBlocked {
    HostUnreachable,
    NetworkUnreachable { tunnel_active: bool },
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
            Ok(None) => {
                refused_rounds = 0;
                latest_blocked = None;
            }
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
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let off_the_lan = addresses_off_the_lan(&interfaces, ON_PHONE);
    let tunnel_active = tunnel_active(&interfaces);
    let mut probes = Vec::new();
    for lan in local_hub_discovery::multicast_interfaces_v4() {
        if !off_the_lan.contains(&IpAddr::V4(lan)) {
            probes.push(multicast_blocked(lan, tunnel_active).await);
        }
    }
    every_lan_refused(probes)
}

/// Whether a tunnel interface carries IPv4. Address-less tunnels don't count:
/// macOS keeps several utun interfaces for its own services.
fn tunnel_active(interfaces: &[Interface]) -> bool {
    interfaces.iter().any(|interface| {
        matches!(interface.ip(), IpAddr::V4(_))
            && TUNNEL_PREFIXES
                .iter()
                .any(|prefix| interface.name.starts_with(prefix))
    })
}

/// Every address on a loopback interface, including aliases like 10.10.10.1
/// on lo0 that aren't loopback addresses themselves. On phones also every
/// address off Wi-Fi and Ethernet, since cellular interfaces can refuse
/// multicast just like a blocked LAN does.
fn addresses_off_the_lan(interfaces: &[Interface], on_phone: bool) -> HashSet<IpAddr> {
    let names_off_the_lan: HashSet<&str> = interfaces
        .iter()
        .filter(|interface| {
            interface.is_loopback() || (on_phone && !is_wifi_or_ethernet(interface))
        })
        .map(|interface| interface.name.as_str())
        .collect();
    interfaces
        .iter()
        .filter(|interface| names_off_the_lan.contains(interface.name.as_str()))
        .map(|interface| interface.ip())
        .collect()
}

fn is_wifi_or_ethernet(interface: &Interface) -> bool {
    WIFI_AND_ETHERNET_PREFIXES
        .iter()
        .any(|prefix| interface.name.starts_with(prefix))
}

fn every_lan_refused(
    probes: Vec<io::Result<Option<LanBlocked>>>,
) -> io::Result<Option<LanBlocked>> {
    if probes.is_empty() || probes.iter().any(|probe| matches!(probe, Ok(None))) {
        return Ok(None);
    }
    let blocked_lans = probes.into_iter().collect::<io::Result<Vec<_>>>()?;
    Ok(blocked_lans.into_iter().flatten().min())
}

async fn multicast_blocked(
    interface: Ipv4Addr,
    tunnel_active: bool,
) -> io::Result<Option<LanBlocked>> {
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
    // Apple's Local Network privacy and reject routes answer EHOSTUNREACH,
    // desktop kill switches ENETUNREACH, firewalls EPERM, and so do Android's
    // Local Network permission and its VPN lockdown. Other errors, like ENOBUFS,
    // say nothing about the LAN.
    let blocked = match err.kind() {
        io::ErrorKind::HostUnreachable => LanBlocked::HostUnreachable,
        io::ErrorKind::NetworkUnreachable => LanBlocked::NetworkUnreachable { tunnel_active },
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
    use if_addrs::{IfAddr, IfOperStatus, Ifv4Addr};

    use super::*;

    fn interface(name: &str, ip: Ipv4Addr) -> Interface {
        Interface {
            name: name.to_string(),
            addr: IfAddr::V4(Ifv4Addr {
                ip,
                netmask: Ipv4Addr::new(255, 255, 255, 0),
                prefixlen: 24,
                broadcast: None,
            }),
            index: None,
            oper_status: IfOperStatus::Up,
            is_p2p: false,
            #[cfg(windows)]
            adapter_name: String::new(),
        }
    }

    fn android_on_wifi_and_mobile_data() -> Vec<Interface> {
        vec![
            interface("lo", Ipv4Addr::LOCALHOST),
            interface("wlan0", Ipv4Addr::new(192, 168, 1, 23)),
            interface("rmnet_data0", Ipv4Addr::new(10, 64, 12, 7)),
            interface("ccmni1", Ipv4Addr::new(10, 70, 3, 9)),
        ]
    }

    #[test]
    fn a_phone_probes_only_wifi() {
        let off_the_lan = addresses_off_the_lan(&android_on_wifi_and_mobile_data(), true);
        assert!(!off_the_lan.contains(&IpAddr::V4(Ipv4Addr::new(192, 168, 1, 23))));
        assert!(off_the_lan.contains(&IpAddr::V4(Ipv4Addr::new(10, 64, 12, 7))));
        assert!(off_the_lan.contains(&IpAddr::V4(Ipv4Addr::new(10, 70, 3, 9))));
    }

    #[test]
    fn a_desktop_probes_every_interface_but_loopback() {
        let off_the_lan = addresses_off_the_lan(&android_on_wifi_and_mobile_data(), false);
        assert_eq!(
            off_the_lan,
            HashSet::from([IpAddr::V4(Ipv4Addr::LOCALHOST)])
        );
    }

    #[test]
    fn an_alias_on_loopback_is_off_the_lan() {
        let interfaces = vec![
            interface("lo0", Ipv4Addr::LOCALHOST),
            interface("lo0", Ipv4Addr::new(10, 10, 10, 1)),
            interface("en0", Ipv4Addr::new(192, 168, 1, 5)),
        ];
        let off_the_lan = addresses_off_the_lan(&interfaces, false);
        assert!(off_the_lan.contains(&IpAddr::V4(Ipv4Addr::new(10, 10, 10, 1))));
        assert!(!off_the_lan.contains(&IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5))));
    }

    #[test]
    fn a_tunnel_with_an_ipv4_address_is_active() {
        let interfaces = vec![
            interface("en0", Ipv4Addr::new(192, 168, 1, 5)),
            interface("utun4", Ipv4Addr::new(10, 2, 0, 2)),
        ];
        assert!(tunnel_active(&interfaces));
    }

    #[test]
    fn no_tunnel_with_an_ipv4_address_is_none_active() {
        assert!(!tunnel_active(&android_on_wifi_and_mobile_data()));
    }

    #[test]
    fn the_webview_reads_the_error_as_a_tag_beside_its_data() {
        assert_eq!(
            serde_json::to_value(LanBlocked::NetworkUnreachable {
                tunnel_active: true
            })
            .unwrap(),
            serde_json::json!({ "error": "network_unreachable", "tunnel_active": true })
        );
        assert_eq!(
            serde_json::to_value(LanBlocked::HostUnreachable).unwrap(),
            serde_json::json!({ "error": "host_unreachable" })
        );
    }

    #[test]
    fn lans_refusing_for_different_reasons_report_the_one_first_in_precedence() {
        assert_eq!(
            every_lan_refused(vec![
                Ok(Some(LanBlocked::PermissionDenied)),
                Ok(Some(LanBlocked::HostUnreachable)),
            ])
            .ok(),
            Some(Some(LanBlocked::HostUnreachable))
        );
    }

    fn refused_by_unreachable_network() -> io::Result<Option<LanBlocked>> {
        Ok(Some(LanBlocked::NetworkUnreachable {
            tunnel_active: false,
        }))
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
            Some(Some(LanBlocked::NetworkUnreachable {
                tunnel_active: false
            }))
        );
    }

    #[test]
    fn a_probe_that_could_not_be_set_up_says_nothing() {
        assert!(
            every_lan_refused(vec![refused_by_unreachable_network(), probe_not_set_up()]).is_err()
        );
    }
}
