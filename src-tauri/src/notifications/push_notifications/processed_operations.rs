//! The operations a push node processes besides the pushed one. Some never get
//! a push of their own: a group's first message, sent before this device
//! subscribed to the group's topic on the push server, arrives only with the
//! rest of the group when the push that invited us is handled.

use std::sync::{LazyLock, Mutex};

use dashchat_node::{Node, Notification, OpNotification, SystemNotification};
use tokio::sync::mpsc;

use crate::filesystem::FileSystem;
use crate::notifications::{self, NotifiedOperationsStore};

static PROCESSED: LazyLock<Mutex<Vec<OpNotification>>> = LazyLock::new(Default::default);

/// Where the push node reports the operations it processes, kept until
/// `announce_processed_operations`. On iOS each one also nudges the app to
/// import what the extension recorded.
pub fn processed_operations_sender() -> mpsc::Sender<Notification> {
    static TX: LazyLock<mpsc::Sender<Notification>> = LazyLock::new(|| {
        let (tx, mut rx) = mpsc::channel::<Notification>(256);
        #[cfg(target_os = "ios")]
        let nudge = super::nse_signal::nudge_on_processed_operations();
        tauri::async_runtime::spawn(async move {
            while let Some(notification) = rx.recv().await {
                if let Some(operation) = announceable_operation(&notification) {
                    PROCESSED.lock().unwrap().push(operation);
                }
                #[cfg(target_os = "ios")]
                let _ = nudge.try_send(notification);
            }
        });
        tx
    });
    TX.clone()
}

/// The operations the app's sync path announces: membership changes arrive as
/// system notifications.
fn announceable_operation(notification: &Notification) -> Option<OpNotification> {
    match notification {
        Notification::Op(operation) => Some(operation.clone()),
        Notification::System(SystemNotification::Membership { topic, header }) => {
            Some(OpNotification {
                topic: *topic,
                header: header.clone(),
                payload: None,
                reference: None,
            })
        }
        Notification::System(_) => None,
    }
}

/// Show what the operations processed so far announce that nothing has
/// announced yet. Run after the pushed operation is recorded, so it is not
/// shown twice.
pub async fn announce_processed_operations(
    node: &Node,
    filesystem: &FileSystem,
) -> anyhow::Result<()> {
    let operations = std::mem::take(&mut *PROCESSED.lock().unwrap());
    if operations.is_empty() {
        return Ok(());
    }
    let store = NotifiedOperationsStore::open(
        &filesystem.notified_operations_db_path(),
        &sqlite_gate::SqliteGate::default(),
    )
    .await?;
    for operation in operations {
        announce(node, &store, &operation).await;
    }
    Ok(())
}

async fn announce(node: &Node, store: &NotifiedOperationsStore, operation: &OpNotification) {
    let Some(mut data) = notifications::build_notification_data(
        node,
        operation.topic,
        &operation.header,
        operation.payload.as_ref(),
    )
    .await
    else {
        return;
    };
    match store
        .record_notified_operation(operation.header.hash())
        .await
    {
        Ok(true) => {}
        Ok(false) => return,
        Err(err) => {
            log::error!("Failed to record notified operation: {err:?}");
            return;
        }
    }
    log::info!(
        "Notifying about an operation processed with a push {}",
        operation.header.hash()
    );
    data.sound.get_or_insert_with(|| "default".to_string());
    match notifications::run_plugin_call(move || tauri_plugin_notification::show(&data)).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => log::error!("Failed to show a processed operation's notification: {err:?}"),
        Err(err) => log::error!("Failed to show a processed operation's notification: {err:?}"),
    }
}
