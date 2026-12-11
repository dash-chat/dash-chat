use std::time::{Duration, Instant};

use patchbay::{IfaceConfig, Lab, LinkCondition, LinkDirection, Router};

use crate::utils::probes::{connects, listen_on};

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
