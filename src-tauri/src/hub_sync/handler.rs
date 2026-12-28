use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use dashchat_node::{Node, Notification, OpNotification, SystemNotification};
use tauri_plugin_network_wake::NetworkWakeContext;
use tokio::sync::mpsc;

use super::known_hubs;
use crate::filesystem::FileSystem;
use crate::node::{node_slot, NodeContext};
use crate::notifications::push_notifications::nse_signal;
use crate::notifications::{self, NotifiedOperationsStore};

/// How often what the app changes meanwhile, its hubs and its chats, is picked
/// up.
const REFRESH_INTERVAL: Duration = Duration::from_secs(30);

/// Runs in the network extension's process, which iOS ends when the device
/// leaves the network.
#[tauri_plugin_network_wake::network_joined]
fn network_joined(context: NetworkWakeContext) {
    panic_policy::install_panic_hook();
    crate::utils::install_crypto_provider();
    if let Err(err) = crate::logger::ios::install_extension_logger(
        &context.data_dir,
        "hub-sync",
        "studio.darksoil.dashchat.NetworkWake",
    ) {
        eprintln!("Failed to install the hub sync logger: {err:?}");
    }
    crate::i18n::init_i18n();

    // Building a node overruns a default stack, as in the push extension.
    let worker = std::thread::Builder::new()
        .name("hub-sync".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || tauri::async_runtime::block_on(sync_with_hubs(context.data_dir)));
    match worker.map(std::thread::JoinHandle::join) {
        Ok(Ok(Ok(()))) => {}
        Ok(Ok(Err(err))) => log::error!("Stopped syncing with hubs: {err:?}"),
        Ok(Err(_)) => log::error!("The hub sync thread panicked"),
        Err(err) => log::error!("Failed to spawn the hub sync thread: {err:?}"),
    }
}

async fn sync_with_hubs(app_root_dir: PathBuf) -> anyhow::Result<()> {
    let filesystem = FileSystem::from_app_root_dir(app_root_dir)?;
    let (notification_tx, notification_rx) = mpsc::channel(1_000);
    let node = node_slot::get_or_build_node(
        filesystem.app_data_dir(),
        NodeContext::for_hub_sync(notification_tx),
    )
    .await
    .context("failed to build the node")?
    .node;
    let notified = NotifiedOperationsStore::open(
        &filesystem.notified_operations_db_path(),
        &sqlite_gate::SqliteGate::default(),
    )
    .await
    .context("failed to open the notified operations store")?;
    log::info!("Syncing with hubs in the background");
    tokio::spawn(announce_operations(node.clone(), notified, notification_rx));

    loop {
        for (mailbox_id, url) in known_hubs::load(filesystem.app_data_dir()) {
            crate::mailbox::keep_hub_registered(&node, &mailbox_id, &url).await;
        }
        tokio::time::sleep(REFRESH_INTERVAL).await;
        if let Err(err) = node.resync().await {
            log::warn!("Failed to pick up the topics the app subscribed to: {err:?}");
        }
    }
}

/// Tells the app of each operation, and the user of those worth a notification.
async fn announce_operations(
    node: Node,
    notified: NotifiedOperationsStore,
    mut processed: mpsc::Receiver<Notification>,
) {
    let nudge = nse_signal::nudge_on_processed_operations();
    while let Some(notification) = processed.recv().await {
        // A full channel holds a nudge already.
        let _ = nudge.try_send(notification.clone());
        if let Some(operation) = announceable_operation(notification) {
            announce(&node, &notified, operation).await;
        }
    }
}

/// Membership changes reach the app's own announcements the same way.
fn announceable_operation(notification: Notification) -> Option<OpNotification> {
    match notification {
        Notification::Op(operation) => Some(operation),
        Notification::System(SystemNotification::Membership { topic, header }) => {
            Some(OpNotification {
                topic,
                header,
                payload: None,
                reference: None,
            })
        }
        Notification::System(_) => None,
    }
}

async fn announce(node: &Node, notified: &NotifiedOperationsStore, operation: OpNotification) {
    if !crate::settings::load_settings_from_data_dir(node.data_path()).notifications_enabled {
        return;
    }
    let Some(mut data) = notifications::unannounced_notification(node, notified, &operation).await
    else {
        return;
    };
    data.sound.get_or_insert_with(|| "default".to_string());
    let shown =
        notifications::run_plugin_call(move || tauri_plugin_notification::show(&data)).await;
    match shown {
        Ok(Ok(())) => log::info!("Announced an operation synced from a hub"),
        Ok(Err(err)) => log::error!("Failed to show a notification: {err:?}"),
        Err(err) => log::error!("Failed to show a notification: {err:?}"),
    }
}
