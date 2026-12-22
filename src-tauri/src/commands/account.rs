#[cfg(mobile)]
use dashchat_node::Node;
#[cfg(desktop)]
use tauri::Manager;
use tauri::{AppHandle, State};

use crate::node::AppNodeManager;

#[tauri::command]
pub async fn delete_account(
    app: AppHandle,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    log::info!("Deleting account...");

    let node = app_node_manager.get().await?;

    #[cfg(mobile)]
    match unregister_fcm_token(&node).await {
        Ok(()) => log::info!("Unregistered FCM token from push notifications server."),
        Err(e) => log::error!("Failed to unregister FCM token, deleting the account anyway: {e:?}"),
    }

    // It has the database open as well.
    #[cfg(all(target_os = "ios", feature = "ios-hub-sync"))]
    if let Err(e) = crate::hub_sync::set_network(&app, None).await {
        log::error!("Failed to stop syncing with hubs in the background: {e:?}");
    }

    node.shutdown().await.map_err(|e| {
        log::error!("Failed to shutdown node while trying to delete account: {e:?}");
        String::from("Failed to delete account.")
    })?;

    // Past this point the node is shut down and the app is unrecoverable: DB pools
    // are closed and any further command would fail. We must always exit/restart,
    // even if data-dir deletion partially fails. Any leftover files are surfaced
    // via logs only.

    #[cfg(desktop)]
    if let Err(e) = crate::mailbox::server::stop_local_mailbox(&app).await {
        log::error!("Failed to stop local mailbox while trying to delete account: {e:?}");
    }

    let data_path = node.data_path();
    if let Err(e) = std::fs::remove_dir_all(&data_path) {
        log::error!("Failed to delete account data dir, retrying once: {e}");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        if let Err(e) = std::fs::remove_dir_all(&data_path) {
            log::error!("Failed to delete account data dir after retry: {e}");
        } else {
            log::info!("Account data dir deleted on retry");
        }
    } else {
        log::info!("Account deleted successfully");
    }

    // Not `app.exit`: tao cannot exit an iOS event loop and panics in its
    // app-state machine, which records a crash shown as a sheet on the next launch.
    #[cfg(mobile)]
    {
        app.cleanup_before_exit();
        std::process::exit(0);
    }

    #[cfg(desktop)]
    {
        tauri::process::restart(&app.env());
    }
}

#[cfg(mobile)]
async fn unregister_fcm_token(node: &Node) -> anyhow::Result<()> {
    use push_notifications_client::client::PushNotificationsClient;
    use push_notifications_client::types::VerifyingKey;

    let client = PushNotificationsClient::new(
        crate::notifications::push_notifications::push_notifications_url(),
    )?;
    let verifying_key = VerifyingKey::from(node.device_id().to_string());
    client.unregister_fcm_token(verifying_key).await
}
