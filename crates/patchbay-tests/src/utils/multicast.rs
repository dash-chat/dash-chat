use patchbay::{Device, Lab};

use crate::utils::probes::{hears_multicast_from, reaches};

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
        format!(
            "filter add dev {dev} parent 1: protocol ipv6 u32 match ip6 dst ff00::/8 flowid 1:2"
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

#[tokio::test]
async fn multicast_reaches_the_devices_on_the_same_network_only() -> anyhow::Result<()> {
    let lab = Lab::new().await?;
    let lan = lab.add_router("lan").build().await?;
    let other = lab.add_router("other").build().await?;
    let alice = lab.add_device("alice").uplink(lan.id()).build().await?;
    let bobbi = lab.add_device("bobbi").uplink(lan.id()).build().await?;
    let carol = lab.add_device("carol").uplink(other.id()).build().await?;

    assert!(hears_multicast_from(&bobbi, &alice).await?);
    assert!(!hears_multicast_from(&carol, &alice).await?);
    Ok(())
}

#[tokio::test]
async fn blocking_multicast_leaves_everything_else_through() -> anyhow::Result<()> {
    let lab = Lab::new().await?;
    let lan = lab.add_router("lan").build().await?;
    let alice = lab.add_device("alice").uplink(lan.id()).build().await?;
    let bobbi = lab.add_device("bobbi").uplink(lan.id()).build().await?;

    block_multicast(&alice).await?;
    assert!(!hears_multicast_from(&bobbi, &alice).await?);
    assert!(reaches(&alice, &bobbi).await?);

    allow_multicast(&alice).await?;
    assert!(hears_multicast_from(&bobbi, &alice).await?);
    Ok(())
}
