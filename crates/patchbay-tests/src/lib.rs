//! The app on virtual networks, built with patchbay's Linux network
//! namespaces: Wi-Fi of every kind, mailboxes across slow links.
//!
//! ```sh
//! cargo nextest run -p patchbay-tests --profile patchbay
//! ```
//!
//! They need unprivileged user namespaces and `tc` and `nft` on the PATH, so
//! the default profile leaves this crate out.
#![cfg(all(test, target_os = "linux"))]

mod hub_host_changes_network;
mod lan_delivery_after_relay_only_address;
mod lan_without_internet;
mod photo_delivery_slow_peer;
mod utils;

/// A process can only enter a user namespace while it has a single thread, and
/// the test harness starts its threads before any test runs.
#[ctor::ctor(unsafe)]
fn enter_user_namespace() {
    patchbay::init_userns().expect("patchbay needs unprivileged user namespaces");
}
