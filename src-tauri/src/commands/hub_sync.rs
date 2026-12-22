use serde::Serialize;
use tauri::AppHandle;

#[derive(Serialize)]
pub struct BackgroundHubSync {
    /// The Wi-Fi network it runs on; `None` while it is off.
    network: Option<String>,
}

/// `None` where this build has no background hub sync.
#[tauri::command]
pub async fn background_hub_sync(app: AppHandle) -> Result<Option<BackgroundHubSync>, String> {
    #[cfg(all(target_os = "ios", feature = "ios-hub-sync"))]
    {
        let network = crate::hub_sync::network(&app)
            .await
            .map_err(|err| format!("{err:?}"))?;
        Ok(Some(BackgroundHubSync { network }))
    }
    #[cfg(not(all(target_os = "ios", feature = "ios-hub-sync")))]
    {
        let _ = app;
        Ok(None)
    }
}

/// Sync with hubs in the background on `network`, or stop doing so.
#[tauri::command]
pub async fn set_background_hub_sync_network(
    network: Option<String>,
    app: AppHandle,
) -> Result<(), String> {
    #[cfg(all(target_os = "ios", feature = "ios-hub-sync"))]
    {
        crate::hub_sync::set_network(&app, network)
            .await
            .map_err(|err| format!("{err:?}"))
    }
    #[cfg(not(all(target_os = "ios", feature = "ios-hub-sync")))]
    {
        let _ = (network, app);
        Err("this build has no background hub sync".into())
    }
}
