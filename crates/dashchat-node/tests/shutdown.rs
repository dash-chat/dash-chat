use std::sync::{Arc, Mutex};
use std::time::Duration;

use dashchat_node::*;
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, SubscriberExt};

const KEY_BUNDLE_RENEWAL_PERIOD: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Default)]
struct LoggedErrors(Arc<Mutex<Vec<String>>>);

impl Visit for LoggedErrors {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0.lock().unwrap().push(format!("{value:?}"));
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for LoggedErrors {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        if *event.metadata().level() == tracing::Level::ERROR {
            event.record(&mut self.clone());
        }
    }
}

/// The app shuts a node down and builds another in the same process, so
/// whatever outlives the shutdown keeps running against closed SQLite pools.
#[tokio::test]
async fn nothing_of_a_shut_down_node_uses_its_closed_store() {
    let dir = tempfile::tempdir().unwrap();
    let node = Node::new(
        dir.path().into(),
        NodeConfig::testing().no_p2p().no_blob_sync(),
        None,
        None,
    )
    .await
    .unwrap();
    node.shutdown().await.unwrap();
    drop(node);

    let errors = LoggedErrors::default();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(errors.clone()));
    tokio::time::pause();
    tokio::time::sleep(KEY_BUNDLE_RENEWAL_PERIOD + Duration::from_secs(1)).await;

    assert_eq!(*errors.0.lock().unwrap(), Vec::<String>::new());
}
