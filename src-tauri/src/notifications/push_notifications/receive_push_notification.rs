use std::path::PathBuf;

use anyhow::{anyhow, Context};
use dashchat_node::topic::{application_log_id, contact_requests_log_id};
use dashchat_node::{AsBody, ChatPayload, Payload, SeqNum, TopicId};
#[cfg(target_os = "android")]
use jni::objects::JClass;
#[cfg(target_os = "android")]
use jni::JNIEnv;
use p2panda::operation::{Header, LogId};
use p2panda_core::Hash;
use tauri_plugin_notification::*;

use crate::filesystem::FileSystem;
use crate::node::node_slot;
use crate::node::NodeContext;
use crate::notifications;

#[cfg(target_os = "android")]
use super::android::setup_android_logs;

#[cfg(target_os = "android")]
static ANDROID_LOGS_ONCE: std::sync::Once = std::sync::Once::new();

#[cfg(target_os = "ios")]
static IOS_LOGGER_ONCE: std::sync::Once = std::sync::Once::new();

/// Just over the 10 MB tail a report attaches, so this file and the previous
/// one together always cover it.
#[cfg(target_os = "ios")]
const MAX_NSE_LOG_SIZE: u64 = 12 * 1024 * 1024;

/// What the handler may spend in all, from its entry: the iOS extension is
/// killed at ~30 s whatever the handler spends on the network.
const HANDLER_BUDGET: std::time::Duration = std::time::Duration::from_secs(25);
pub(super) const OP_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);
pub(super) const RECONNECT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
/// How long a cloud mailbox registration may hold up the handler at a time. A
/// hanging connect otherwise takes up to the HTTP client's 10 s timeout.
const REGISTER_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Entry point called by the FirebaseMessagingService when a push notification arrives.
/// Fetches the operation referenced by the push and builds a user-facing notification, dedup'd
/// against the main app's sync pipeline. Android may freeze the process once this returns.
#[tauri_plugin_notification::receive_push_notification]
pub fn receive_push_notification(
    notification: NotificationData,
    context: ReceivePushNotificationContext,
) -> Option<NotificationData> {
    let handler_deadline = tokio::time::Instant::now() + HANDLER_BUDGET;
    panic_policy::install_panic_hook();

    // iOS never sets `APP_HANDLE` because the NSE runs in a separate process.
    #[cfg(target_os = "android")]
    let main_app_alive = crate::APP_HANDLE.get().is_some();
    #[cfg(not(target_os = "android"))]
    let main_app_alive = false;

    if main_app_alive {
        log::info!("Push arrived while main app is alive; fetching via the live node");
    } else {
        crate::utils::install_crypto_provider();

        #[cfg(target_os = "android")]
        ANDROID_LOGS_ONCE.call_once(|| {
            unsafe { setup_android_logs() };
            if let Err(err) = crate::logger::android::install_push_logger(&context.data_dir) {
                eprintln!("Failed to install the push process's logger: {err:?}");
            }
        });
        #[cfg(target_os = "ios")]
        IOS_LOGGER_ONCE.call_once(|| {
            if let Err(err) = setup_ios_file_logger(&context.data_dir) {
                log::warn!(
                    "Failed to set up NSE file logger; falling back to os_log only: {err:?}"
                );
                let _ = oslog::OsLogger::new("studio.darksoil.dashchat.PushNotificationsExtension")
                    .level_filter(log::LevelFilter::Debug)
                    .init();
            }
        });
        crate::i18n::init_i18n();
    }

    log::info!("Received push notification: {notification:?}");

    // The thread a push arrives on has a small, platform-chosen stack (~1 MB on
    // the iOS Notification Service Extension) — too small for the deeply-nested
    // node-init future (iroh + sqlx + encryption polled inline by `block_on`),
    // which overruns the stack guard page and crashes the process.
    let data_dir = context.data_dir;
    let worker = std::thread::Builder::new()
        .name("push-notification-worker".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            tauri::async_runtime::block_on(handle_push_notifications_with_fallback_messages(
                notification,
                data_dir,
                handler_deadline,
            ))
        });
    match worker {
        Ok(worker) => worker
            .join()
            .expect("push-notification worker thread panicked"),
        Err(err) => {
            log::error!("Failed to spawn the push-notification worker thread: {err:?}");
            Some(notifications::new_message_generic_notification())
        }
    }
}

#[cfg(target_os = "ios")]
fn setup_ios_file_logger(data_dir: &std::path::Path) -> anyhow::Result<()> {
    let fs = FileSystem::from_app_root_dir(data_dir.to_path_buf())?;
    let logs_dir = fs.app_root_dir().join("logs-nse");
    std::fs::create_dir_all(&logs_dir)?;
    let log_path = logs_dir.join("notification-service.log");

    // Rotate rather than clear: a report attaches every `*.log` here, and a
    // cleared file would leave it with only the pushes since the rotation.
    if let Ok(metadata) = std::fs::metadata(&log_path) {
        if metadata.len() > MAX_NSE_LOG_SIZE {
            let _ = std::fs::rename(
                &log_path,
                logs_dir.join("notification-service.previous.log"),
            );
        }
    }

    crate::logger::ios::install_push_extension_logger(&log_path)
}

async fn handle_push_notifications_with_fallback_messages(
    notification: NotificationData,
    data_dir: PathBuf,
    handler_deadline: tokio::time::Instant,
) -> Option<NotificationData> {
    match handle_push_notification(notification, data_dir, handler_deadline).await {
        Ok(result) => {
            if let Some(data) = &result {
                log::info!(
                    "Successfully processed push notification, showing notification: {:?}.",
                    data
                );
            } else {
                log::info!(
                    "Successfully processed push notification, no actual notification needs to be shown.",
                );
            }
            result
        }
        Err(err) => {
            log::error!("Failed to handle push notification: {err:?}");
            None
        }
    }
}

/// Retries reaching the cloud mailbox while a push waits for its operation.
///
/// A mailbox that is not tracked yet is registered again, since a node built for
/// a push has no registration retry of its own. A mailbox already polling on the
/// Active cadence is left alone, since extra probes there only pile up errors
/// fast enough to flip the connection status on a brief hiccup.
async fn reconnect_cloud_mailbox(
    node: &dashchat_node::Node,
    cloud_id: &mut Option<mailbox_client::MailboxId>,
    attempt: &mut Option<crate::setup::CloudMailboxAttempt>,
) {
    if cloud_id.is_none() {
        *cloud_id = crate::mailbox::cloud_mailbox_id(node).await;
    }
    let tracked = match cloud_id.as_ref() {
        Some(id) => node.mailboxes.tracked_mailbox(id).await,
        None => None,
    };
    let (Some(id), Some(mailbox)) = (cloud_id.clone(), tracked) else {
        if crate::setup::track_cloud_mailbox_with_timeout(node, REGISTER_WAIT, attempt).await {
            // Re-resolve next time: the id the server reported can differ from a
            // stale persisted one, which would otherwise never become tracked.
            *cloud_id = None;
        }
        return;
    };
    let status = mailbox.health().borrow().status;
    if status != mailbox_client::SyncStatus::Active {
        node.mailboxes.probe(id).await;
    }
}

async fn handle_push_notification(
    notification: NotificationData,
    app_data_root: PathBuf,
    handler_deadline: tokio::time::Instant,
) -> anyhow::Result<Option<NotificationData>> {
    // Title = topic ID (hex), Body = operation ID ("author_hex.log_hex:seq_num")
    let topic_hex = notification
        .title
        .as_deref()
        .context("notification has no title")?;
    let op_id = notification
        .body
        .as_deref()
        .context("notification has no body")?;

    let (log_key, seq_str) = op_id
        .split_once(':')
        .context("op_id missing ':' separator")?;
    let seq_num: SeqNum = seq_str.parse().context("failed to parse seq_num")?;
    let (author_hex, log_hex) = log_key.split_once('.').unwrap_or((log_key, ""));

    let author_bytes: [u8; 32] = hex::decode(author_hex)
        .context("failed to hex-decode author")?
        .try_into()
        .map_err(|_| anyhow!("author bytes are not 32 bytes long"))?;
    let verifying_key = p2panda_core::VerifyingKey::from_bytes(&author_bytes)
        .context("failed to construct public key")?;

    let topic_bytes: [u8; 32] = hex::decode(topic_hex)
        .context("failed to hex-decode log")?
        .try_into()
        .map_err(|_| anyhow!("topic_id bytes are not 32 bytes long"))?;
    let topic_id = TopicId::try_from(topic_bytes)?;

    let Some(log_id) = notifiable_log(topic_id, log_hex) else {
        log::debug!("Ignoring a push for a control log of {topic_hex}.");
        return Ok(None);
    };

    let filesystem = FileSystem::from_app_root_dir(app_data_root)?;
    // The setting alone, unlike `are_notifications_enabled`: there is no app
    // here to ask the OS through, and with the permission denied the OS drops
    // whatever this returns anyway.
    if !crate::settings::load_settings_from_filesystem(&filesystem).notifications_enabled {
        log::info!("Notifications are disabled: ignoring the push notification.");
        return Ok(None);
    }
    let app_data_dir = filesystem.app_data_dir();

    log::info!(
        "Using data path to get or build the dash chat node: {:?}.",
        app_data_dir
    );

    let acquired = node_slot::get_node_for_push_notification(
        app_data_dir,
        NodeContext::for_push_notifications(Some(
            super::processed_operations::processed_operations_sender(),
        )),
    )
    .await
    .context("failed to get node")?;
    let node = acquired.node;

    log::info!("dashchat node built successfully.");

    // A member removed from a space still gets its pushes, and can read none of them.
    if crate::notifications::space_membership(&node, topic_id).await? == Some(false) {
        log::info!("Ignoring a push for a space we were removed from: {topic_hex}.");
        return Ok(None);
    }

    let pushed = wait_for_pushed_operation_notification(
        node.clone(),
        &filesystem,
        topic_id,
        log_id,
        verifying_key,
        seq_num,
        handler_deadline,
    )
    .await;
    if let Err(err) =
        super::processed_operations::announce_processed_operations(&node, &filesystem).await
    {
        log::error!("Failed to announce the operations processed with the push: {err:?}");
    }
    pushed
}

/// The log a push names, when its operations can be worth a notification: a
/// space's application log, or an inbox's log of contact requests.
/// Space, group and key bundle logs reach the mailbox too, and yield `None`.
fn notifiable_log(topic_id: TopicId, log_hex: &str) -> Option<LogId> {
    let application_log = application_log_id(topic_id);
    if log_hex.is_empty() {
        return Some(application_log);
    }
    [application_log, contact_requests_log_id(topic_id)]
        .into_iter()
        .find(|log_id| dashchat_node::LogId::from(*log_id).to_hex() == log_hex)
}

async fn wait_for_pushed_operation_notification(
    node: dashchat_node::Node,
    filesystem: &FileSystem,
    topic_id: TopicId,
    log_id: LogId,
    verifying_key: p2panda_core::VerifyingKey,
    seq_num: SeqNum,
    handler_deadline: tokio::time::Instant,
) -> anyhow::Result<Option<NotificationData>> {
    let op_id = format!("{}:{seq_num}", dashchat_node::DeviceId::from(verifying_key));
    let topic_hex = topic_id.to_hex();

    // On every push, not once per node: the extension caches its node for hours
    // and its networking is often not up on the cold-start push. The `/health`
    // round trip also refreshes the mailbox's dialing address. Track it as a
    // fetch source only: `register_cloud_mailbox`'s up-to-10s endpoint wait
    // would eat the extension's ~30 s budget. Bounded, since the wait below
    // keeps retrying.
    let mut cloud_mailbox_attempt = None;
    crate::setup::track_cloud_mailbox_with_timeout(
        &node,
        REGISTER_WAIT,
        &mut cloud_mailbox_attempt,
    )
    .await;

    // Probe rather than wake: the push proves the cloud mailbox is up, not that
    // this device can reach it, and a wakeup would reset the connection status
    // on every push.
    crate::mailbox::probe_cloud_mailbox(&node).await;

    // Poll for the operation to arrive
    // PERF: consider adding the ability for the op store to notify when an op is stored,
    //     instead of polling
    let device_id = dashchat_node::DeviceId::from(verifying_key);
    // `get_log`'s `from` is exclusive (maps to p2panda's `after`), so subtract 1
    // to include seq_num itself. seq_num == 0 → None means "from the start".
    let from = seq_num.checked_sub(1);
    let mut entry = None;
    let mut cloud_id = None;
    let mut next_reconnect = tokio::time::Instant::now() + RECONNECT_INTERVAL;
    while tokio::time::Instant::now() < handler_deadline {
        if tokio::time::Instant::now() >= next_reconnect {
            reconnect_cloud_mailbox(&node, &mut cloud_id, &mut cloud_mailbox_attempt).await;
            next_reconnect = tokio::time::Instant::now() + RECONNECT_INTERVAL;
        }
        let log = node
            .op_store
            .get_log(&device_id, &log_id, from)
            .await
            .map_err(|err| anyhow!("failed to read op log: {err:?}"))?;
        // An encrypted operation is not read until its secret arrives, and a later one may be.
        entry = log.into_iter().find(|op| op.header.seq_num == seq_num);
        if entry.is_some() {
            break;
        }
        tokio::time::sleep(OP_POLL_INTERVAL).await;
    }

    let Some(operation) = entry else {
        log::warn!(
            "Operation {op_id} in log {topic_hex} not found after polling, showing generic notification"
        );
        return Ok(Some(notifications::new_message_generic_notification()));
    };

    let payload = match &operation.body {
        Ok(Some(body)) => Some(
            Payload::try_from_body(body)
                .map_err(|err| anyhow!("failed to decode payload: {err:?}"))?,
        ),
        Ok(None) => None,
        Err(err) => {
            log::warn!("Operation {op_id} is unreadable, showing generic notification: {err}");
            None
        }
    };

    let Some((data, notified)) = notification_for_pushed_operation(
        &node,
        topic_id,
        &operation.header,
        payload.as_ref(),
        handler_deadline,
    )
    .await
    else {
        return Ok(None);
    };
    log::info!("Notifying about a pushed operation {notified}");

    let notified_operations_store = crate::notifications::NotifiedOperationsStore::open(
        &filesystem.notified_operations_db_path(),
        &sqlite_gate::SqliteGate::default(),
    )
    .await
    .context("failed to open notified operations store")?;
    match notified_operations_store
        .record_notified_operation(notified)
        .await
    {
        Ok(false) => {
            log::info!("Skipping push notification for op {op_id}: already notified");
            return Ok(None);
        }
        Ok(true) => {}
        Err(err) => {
            log::error!("Failed to record notified operation: {err:?} — proceeding anyway");
        }
    }

    Ok(Some(data))
}

async fn notification_for_pushed_operation(
    node: &dashchat_node::Node,
    topic_id: TopicId,
    header: &Header,
    payload: Option<&Payload>,
    handler_deadline: tokio::time::Instant,
) -> Option<(NotificationData, Hash)> {
    let author = dashchat_node::DeviceId::from(header.verifying_key);
    match node.projection.is_author_blocked(&author).await {
        Ok(false) => {}
        Ok(true) => return None,
        Err(err) => {
            log::error!("Failed to check whether {author:?} is blocked: {err:?}");
            return None;
        }
    }
    if let Some(data) =
        notifications::build_notification_data(node, topic_id, header, payload).await
    {
        return Some((data, header.hash()));
    }
    match payload {
        Some(Payload::Chat(ChatPayload::JoinGroup {
            chat_id,
            add_member_operation_hash,
        })) => {
            let notification = super::group_invitation::wait_for_added_us_notification(
                node,
                header,
                *chat_id,
                *add_member_operation_hash,
                handler_deadline,
            )
            .await;
            super::group_invitation::wait_until_group_is_subscribed_on_push_server(
                *chat_id,
                handler_deadline,
            )
            .await;
            notification
        }
        _ => None,
    }
}
