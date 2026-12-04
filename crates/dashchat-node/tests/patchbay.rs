//! Tests on virtual networks; see `patchbay_utils` for what they need to run.
#![cfg(target_os = "linux")]

mod common;
#[path = "patchbay/lan_delivery_after_relay_only_address.rs"]
mod lan_delivery_after_relay_only_address;
#[path = "patchbay/lan_without_internet.rs"]
mod lan_without_internet;
#[path = "patchbay/photo_delivery_slow_peer.rs"]
mod photo_delivery_slow_peer;

#[ctor::ctor(unsafe)]
fn enter_user_namespace() {
    patchbay_utils::enter_user_namespace();
}
