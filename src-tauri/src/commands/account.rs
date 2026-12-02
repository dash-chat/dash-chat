use std::path::Path;

#[cfg(mobile)]
use dashchat_node::Node;
#[cfg(desktop)]
use tauri::Manager;
use tauri::{AppHandle, Runtime, State};

use crate::filesystem::FileSystem;
use crate::node::AppNodeManager;

#[tauri::command]
pub async fn delete_account(
    app: AppHandle,
    app_node_manager: State<'_, AppNodeManager>,
) -> Result<(), String> {
    log::info!("Deleting account...");

    let node = app_node_manager.get().await?;
    let error_reporting_dir = FileSystem::new(&app)
        .map_err(|e| e.to_string())?
        .error_reporting_dir();

    #[cfg(mobile)]
    match unregister_fcm_token(&node).await {
        Ok(()) => log::info!("Unregistered FCM token from push notifications server."),
        Err(e) => log::error!("Failed to unregister FCM token, deleting the account anyway: {e:?}"),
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

    delete_account_data(&app, &node.data_path(), &error_reporting_dir).await;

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

async fn delete_account_data<R: Runtime>(
    app: &AppHandle<R>,
    data_path: &Path,
    error_reporting_dir: &Path,
) {
    if let Err(e) = std::fs::remove_dir_all(data_path) {
        log::error!("Failed to delete account data dir, retrying once: {e}");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        if let Err(e) = std::fs::remove_dir_all(data_path) {
            log::error!("Failed to delete account data dir after retry: {e}");
        } else {
            log::info!("Account data dir deleted on retry");
        }
    } else {
        log::info!("Account deleted successfully");
    }

    // What the reporting plugin keeps lives outside the data dir: the contact
    // email, and reports that carry it.
    if let Err(e) = tauri_plugin_sentry_reporting::erase(app, error_reporting_dir) {
        log::error!("Failed to erase what error reporting kept: {e}");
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

#[cfg(test)]
mod tests {
    use super::*;

    use tauri::test::{mock_builder, mock_context, noop_assets};
    use tauri_plugin_sentry_reporting::{contact_email, Config};

    #[tokio::test]
    async fn deleting_an_account_erases_what_error_reporting_kept() {
        let app_root = tempfile::tempdir().unwrap();
        let data_path = app_root.path().join("data");
        let error_reporting_dir = app_root.path().join("error-reporting");
        std::fs::create_dir_all(&data_path).unwrap();
        std::fs::create_dir_all(&error_reporting_dir).unwrap();
        contact_email::save(&error_reporting_dir, Some("jane@example.org")).unwrap();
        let app = mock_builder()
            .plugin(tauri_plugin_sentry_reporting::init(Config {
                dsn: "https://key@example.invalid/1".parse().unwrap(),
                release: "dash-chat@0.0.0".into(),
                environment: "test".into(),
                redact: vec![],
                logs_dir: app_root.path().join("logs"),
                extra_logs_dirs: vec![],
                data_dir: error_reporting_dir.clone(),
            }))
            .build(mock_context(noop_assets()))
            .unwrap();

        delete_account_data(app.handle(), &data_path, &error_reporting_dir).await;

        assert!(!data_path.exists());
        assert_eq!(contact_email::load(&error_reporting_dir), None);
    }

    #[tokio::test]
    async fn deleting_an_account_erases_what_a_build_with_error_reporting_left() {
        let app_root = tempfile::tempdir().unwrap();
        let data_path = app_root.path().join("data");
        let error_reporting_dir = app_root.path().join("error-reporting");
        std::fs::create_dir_all(&data_path).unwrap();
        std::fs::create_dir_all(&error_reporting_dir).unwrap();
        contact_email::save(&error_reporting_dir, Some("jane@example.org")).unwrap();
        let app_without_error_reporting =
            mock_builder().build(mock_context(noop_assets())).unwrap();

        delete_account_data(
            app_without_error_reporting.handle(),
            &data_path,
            &error_reporting_dir,
        )
        .await;

        assert_eq!(contact_email::load(&error_reporting_dir), None);
    }
}
