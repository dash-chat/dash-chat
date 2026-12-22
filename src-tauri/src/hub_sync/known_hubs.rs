//! The hubs the app has found, kept for the extension: browsing for them takes
//! Apple's multicast entitlement, which only the app has.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Hub urls by mailbox id.
pub(crate) type KnownHubs = BTreeMap<String, String>;

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("known-hubs.json")
}

pub(crate) fn load(data_dir: &Path) -> KnownHubs {
    std::fs::read(path(data_dir))
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

/// A hub keeps its last url once it is gone: it may be back when the app is
/// not there to find it.
pub(crate) fn remember(data_dir: &Path, mailbox_id: &str, url: &str) -> anyhow::Result<()> {
    let mut hubs = load(data_dir);
    if hubs.get(mailbox_id).is_some_and(|known| known == url) {
        return Ok(());
    }
    hubs.insert(mailbox_id.to_string(), url.to_string());
    let written = path(data_dir).with_extension("json.new");
    std::fs::write(&written, serde_json::to_vec(&hubs)?)?;
    // Whole, for the extension reading it meanwhile.
    std::fs::rename(written, path(data_dir))?;
    Ok(())
}
