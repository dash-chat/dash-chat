//! Syncing with local hubs in the background on iPhones: a network extension
//! runs [`handler`] while the device is on the Wi-Fi the user picked, also with
//! the app closed.

mod handler;
pub(crate) mod known_hubs;

use tauri::AppHandle;
use tauri_plugin_network_wake::{NetworkWakeExt, WatchOptions};

/// The Wi-Fi network hubs are synced with on in the background, if any.
pub(crate) async fn network(app: &AppHandle) -> anyhow::Result<Option<String>> {
    let status = app.network_wake().status().await?;
    Ok(status
        .networks
        .into_iter()
        .next()
        .filter(|_| status.watching))
}

pub(crate) async fn set_network(app: &AppHandle, network: Option<String>) -> anyhow::Result<()> {
    match network {
        Some(network) => {
            let options = WatchOptions {
                networks: vec![network],
                ethernet: false,
                config: serde_json::Value::Null,
            };
            app.network_wake().watch(options).await?;
        }
        None => app.network_wake().unwatch().await?,
    }
    Ok(())
}
