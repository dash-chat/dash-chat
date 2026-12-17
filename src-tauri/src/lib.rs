#[cfg(target_os = "android")]
use crate::background::NodeBackgroundService;

#[cfg(target_os = "android")]
mod background;
mod blob_protocol;
mod commands;
mod device_info;
mod error;
mod filesystem;
mod i18n;
mod logger;
pub mod mailbox;
#[cfg(desktop)]
mod media_drop;
mod node;
mod notifications;
mod pending_navigations;
mod redaction;
mod sentry;
mod settings;
mod setup;
mod utils;

#[cfg(target_os = "android")]
mod android_init;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(desktop)]
mod menu;
#[cfg(desktop)]
mod tray;

/// Global AppHandle so that code running outside the normal Tauri lifecycle
/// (e.g. Android's `receive_push_notification`) can query window state.
pub(crate) static APP_HANDLE: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    panic_policy::install_panic_hook();
    crate::utils::install_crypto_provider();

    filesystem::init_data_dir();

    i18n::init_i18n();

    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_system_theme::init())
        .plugin(tauri_plugin_wifi::init());

    #[cfg(mobile)]
    {
        builder = builder
            .plugin(tauri_plugin_barcode_scanner::init())
            .plugin(tauri_plugin_view::init())
            .plugin(tauri_plugin_network_interfaces::init());
    }
    #[cfg(target_os = "android")]
    {
        builder = builder.plugin(tauri_plugin_android_fs::init());
        builder = builder.plugin(tauri_plugin_medialibrary::init());
        builder = builder.plugin(
            tauri_plugin_lifecycle::Builder::new()
                .on_pause(|app| async move {
                    log::info!("[android-lifecycle] on_pause fired (onStop)");
                    background::lifecycle::on_pause(app).await;
                })
                .on_resume(|app| async move {
                    log::info!("[android-lifecycle] on_resume fired (onStart)");
                    background::lifecycle::on_resume(app).await;
                })
                .build(),
        );
    }
    #[cfg(target_os = "ios")]
    {
        builder = builder.plugin(tauri_plugin_ios_photos::init());
        // Stop database writes on background so iOS can suspend the app with its
        // node alive and without a 0xdead10cc kill.
        builder = builder.plugin(
            tauri_plugin_lifecycle::Builder::new()
                .on_pause(|app| async move {
                    use tauri::Manager;
                    if let Some(app_node_manager) = app.try_state::<node::AppNodeManager>() {
                        app_node_manager.pause().await;
                    }
                })
                .on_resume(|app| async move {
                    use tauri::Manager;
                    if let Some(app_node_manager) = app.try_state::<node::AppNodeManager>() {
                        app_node_manager.resume(&app).await;
                    }
                })
                .build(),
        );
    }
    // E2E tests run multiple built instances side-by-side; skip single-instance,
    // updater, and MCP bridge plugins. macOS has no WebDriver for WKWebView, so
    // the e2e harness drives the app through a W3C server embedded here, on
    // the port TAURI_WEBDRIVER_PORT names.
    #[cfg(all(not(mobile), feature = "e2e-tests"))]
    {
        builder = builder.plugin(tauri_plugin_wdio_webdriver::init());
    }
    #[cfg(all(not(mobile), not(feature = "e2e-tests")))]
    {
        if !tauri::is_dev() {
            // single-instance must be registered before deep-link so it can
            // forward deep link URLs from a second process to this one.
            builder = builder
                .plugin(tauri_plugin_single_instance::init(
                    move |app, _argv, _cwd| {
                        use tauri::Manager;

                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.set_focus();
                        } else if let Err(err) = tray::show_or_create_main_window(app) {
                            log::error!("Failed to show/create main window: {err:?}");
                        }
                    },
                ))
                // After single-instance, so launching a second copy from the
                // disk image focuses the running app instead of replacing it.
                .plugin(tauri_plugin_move_to_applications::init(
                    tauri_plugin_move_to_applications::Prompt {
                        title: sonix_i18n::t!("moveToApplicationsTitle"),
                        message: sonix_i18n::t!("moveToApplicationsMessage"),
                        move_button: sonix_i18n::t!("moveToApplicationsMove"),
                        cancel_button: sonix_i18n::t!("moveToApplicationsNotNow"),
                    },
                ))
                .plugin(tauri_plugin_autostart::init(
                    tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                    Some(vec!["--minimized"]),
                ))
                .plugin(tauri_plugin_updater::Builder::new().build())
                .plugin(tauri_plugin_keepawake::init());
        }
    }

    // MCP bridge for Claude Code to drive the running desktop app. Dev-only:
    // the WebSocket server never starts in production builds. E2E runs its own
    // multi-instance harness, so skip it there.
    #[cfg(desktop)]
    if tauri::is_dev() && !cfg!(feature = "e2e-tests") {
        builder = builder.plugin(tauri_plugin_mcp_bridge::init());
    }

    builder = builder
        .plugin(tauri_plugin_subscriptions::init())
        .register_asynchronous_uri_scheme_protocol("irohblob", blob_protocol::handle)
        .invoke_handler(tauri::generate_handler![
            device_info::display::log_webview_info,
            commands::logs::get_log,
            commands::logs::get_preaccept_ops,
            commands::logs::get_authors,
            commands::profile::set_profile,
            commands::profile::get_profile,
            commands::account::delete_account,
            commands::devices::my_device_group_topic,
            commands::contacts::my_device_id,
            commands::contacts::my_agent_id,
            commands::contacts::agent_for_device,
            commands::contacts::create_contact_code,
            commands::contacts::add_contact,
            commands::contacts::accept_contact,
            commands::contacts::active_inbox_topics,
            commands::contacts::block_contact,
            commands::contacts::unblock_contact,
            commands::contacts::report_contact,
            commands::chats::send_message,
            commands::chats::edit_message,
            commands::chats::delete_message,
            commands::chats::delete_message_for_me,
            commands::chats::get_tombstones,
            commands::chats::get_message_acks,
            commands::chats::send_reaction,
            commands::chats::mark_messages_read,
            commands::chats::create_group,
            commands::chats::set_group_info,
            commands::chats::add_group_member,
            commands::chats::remove_group_member,
            commands::chats::promote_group_member_to_admin,
            commands::chats::leave_group,
            commands::chats::get_group_chats,
            commands::chats::get_group_members,
            commands::chats::get_group_control_log,
            commands::messages::get_timeline_page,
            commands::messages::get_messages,
            commands::messages::get_versions,
            commands::messages::search_messages,
            commands::messages::get_message_nearest_to,
            commands::messages::get_delivery_markers,
            commands::messages::get_read_markers,
            commands::messages::mark_messages_as_read,
            commands::messages::send_message_in_reply,
            commands::messages::edit_message_text,
            commands::messages::react_to_message,
            commands::messages::delete_message_for_everyone,
            commands::messages::delete_message_only_for_me,
            commands::settings::get_settings,
            commands::settings::set_setting,
            #[cfg(not(mobile))]
            commands::settings::set_local_mailbox_enabled,
            commands::settings::set_p2p_enabled,
            commands::mailbox_state::mailbox_subscribe_active_ids,
            commands::mailbox_state::mailbox_subscribe_all_ids,
            commands::mailbox_state::mailbox_subscribe_connection_state,
            commands::mailbox_state::mailbox_subscribe_sync_state,
            commands::mailbox_state::mailbox_subscribe_cloud_id,
            commands::online_peers::subscribe_to_online_peers,
            commands::lan_multicast::subscribe_to_lan_multicast_blocked,
            commands::media::save_blob_to_cache,
            commands::voice::transcode_voice_message,
            pending_navigations::take_pending_navigations,
        ])
        .plugin(tauri_plugin_virtual_keyboard::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_sharekit::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_audio_recorder::init())
        .plugin(tauri_plugin_opener::init());

    #[cfg(target_os = "android")]
    {
        builder = builder.plugin(tauri_plugin_background_service::init_with_service(|| {
            NodeBackgroundService::new()
        }));
    }

    builder
        .on_window_event(|window, event| match event {
            #[cfg(desktop)]
            tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) => {
                media_drop::handle_drop_event(window, paths)
            }
            _ => {}
        })
        .setup(move |app| {
            // The e2e harness runs several instances side by side, driven
            // through their webviews: a window covered by another stops
            // animating, and nothing that fades in ever shows there.
            #[cfg(all(not(mobile), feature = "e2e-tests"))]
            {
                use tauri::Manager;
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.set_always_on_top(true);
                }
            }

            #[cfg(any(target_os = "linux", windows))]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                if let Err(err) = app.deep_link().register_all() {
                    log::error!("Failed to register deep links: {err:?}");
                }
            }

            pending_navigations::setup(app.handle());

            let handle = app.handle().clone();

            let result: anyhow::Result<()> =
                tauri::async_runtime::block_on(async move { setup::async_setup(handle).await });

            result?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            #[cfg(mobile)]
            let _ = (app_handle, event); // unused on mobile; used in the cfg(desktop) block below
            #[cfg(desktop)]
            match event {
                tauri::RunEvent::ExitRequested { api, .. } => {
                    use tauri::Manager;
                    // When the local mailbox is running, an OS-level quit (closing the window,
                    // Cmd+Q, dock Quit) should not terminate the app — close any open window to
                    // free the webview and keep the mailbox server running in the tray. The tray
                    // "Quit" item is the only path that exits.
                    if settings::load_mailbox_enabled(app_handle) {
                        api.prevent_exit();
                        if let Some(window) = app_handle.get_webview_window("main") {
                            let _ = window.close();
                        }
                    }
                }
                // macOS fires Reopen when the dock icon is clicked. The window is destroyed while
                // the mailbox runs in the background, so rebuild it here.
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Reopen { .. } => {
                    if let Err(err) = tray::show_or_create_main_window(app_handle) {
                        log::error!("Failed to show/create main window on reopen: {err:?}");
                    }
                }
                _ => {}
            }
        });
}
