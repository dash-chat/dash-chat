//! The network conditions patchbay tests across the workspace run under.
//!
//! A crate keeps its patchbay tests in a test binary named `patchbay`, which
//! is what the `patchbay` nextest profile and workflow pick up:
//!
//! ```sh
//! cargo nextest run --workspace --test patchbay --profile patchbay
//! ```
//!
//! They need unprivileged user namespaces and `tc` and `nft` on the PATH.
#![cfg(target_os = "linux")]

use patchbay::{Device, IfaceConfig, LinkCondition, LinkDirection, Router};

/// For a `#[ctor::ctor]` of the test binary: a process can only enter a user
/// namespace while it has a single thread, and the test harness starts its
/// threads before any test runs.
pub fn enter_user_namespace() {
    patchbay::init_userns().expect("patchbay needs unprivileged user namespaces");
}

/// The Wi-Fi a device can be on. Two devices on one Wi-Fi talk through its access
/// point, so what reaches one from the other has crossed two such links.
///
/// None of them varies the delay from packet to packet: netem reorders packets
/// when it does, which Wi-Fi does not.
#[derive(Clone, Copy, Debug)]
pub enum Wifi {
    Reliable,
    Good,
    Congested,
    EdgeOfRange,
}

/// A device's link to `router`, as a Wi-Fi of that kind makes it.
pub fn on_wifi(router: &Router, wifi: Wifi) -> IfaceConfig {
    let link = IfaceConfig::routed(router.id());
    let condition = match wifi {
        Wifi::Reliable => return link,
        Wifi::Good => LinkCondition::wifi().jitter_ms(0),
        Wifi::Congested => LinkCondition::wifi_bad().jitter_ms(0),
        Wifi::EdgeOfRange => LinkCondition::new()
            .rate_mbit(5)
            .rtt_ms(50)
            .bursty_loss(2.5),
    };
    link.condition(condition, LinkDirection::Both)
}

pub async fn block_multicast(device: &Device) -> anyhow::Result<()> {
    let dev = device.default_iface().unwrap().name().to_string();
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
        run_on(device, "tc", &args).await?;
    }
    Ok(())
}

pub async fn allow_multicast(device: &Device) -> anyhow::Result<()> {
    let dev = device.default_iface().unwrap().name().to_string();
    run_on(device, "tc", &format!("qdisc del dev {dev} root")).await?;
    Ok(())
}

pub async fn run_on(device: &Device, program: &str, args: &str) -> anyhow::Result<String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args.split_whitespace())
        .stdout(std::process::Stdio::piped());
    let output = device.spawn_command(cmd)?.wait_with_output().await?;
    anyhow::ensure!(
        output.status.success(),
        "{program} {args} failed: {}",
        output.status
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}
