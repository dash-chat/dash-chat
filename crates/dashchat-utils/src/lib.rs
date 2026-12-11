#[cfg(feature = "iroh")]
pub mod blob_sync;
mod derive_watch;
#[cfg(feature = "iroh")]
pub mod endpoint;
mod fetch_loop;
#[cfg(feature = "iroh")]
pub mod local_hub;
mod retry_with_backoff;

#[cfg(feature = "cbor")]
pub mod cbor;
pub mod futures;

pub use derive_watch::derive_watch;
pub use fetch_loop::{fetch_loop, FetchConfig, FetchPool};
pub use retry_with_backoff::retry_with_backoff;

/// A position in an append-only log, shared by every layer that handles one:
/// p2panda operations, the op store, and the mailbox protocol.
///
/// MUST stay the same type as `p2panda_core::SeqNum`; `dashchat-node` asserts
/// that at compile time. The two used to differ in width, which silently
/// narrowed sequence numbers wherever the store and the mailbox met.
pub type SeqNum = u32;

pub const NETWORK_ID: &[u8; 32] = b"usability, reliability, security";

#[cfg(feature = "iroh")]
pub static RELAY_URL: std::sync::LazyLock<iroh::RelayUrl> = std::sync::LazyLock::new(|| {
    option_env!("E2E_RELAY_URL")
        .unwrap_or("https://euc1-1.relay.guillemcordoba.dash-chat.iroh.link/")
        .parse()
        .expect("valid relay URL")
});

/// Setting up a connection on a loaded mobile network alone can take several
/// seconds, so the connect budget matches Signal's 15 s. The request budget
/// covers the connect too.
pub const HTTP_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
pub const HTTP_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

pub use netwatch_http_client::Client as HttpClient;

pub fn http_client() -> Result<HttpClient, reqwest::Error> {
    HttpClient::new(configure_http_client)
}

fn configure_http_client() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder()
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .timeout(HTTP_REQUEST_TIMEOUT);
    // The e2e mailbox serves TLS so that a degraded link slows the handshake,
    // which the connect timeout covers, as a real network does. DER because
    // native-tls only parses PEM on macOS and panics on iOS.
    #[cfg(feature = "e2e-test-ca")]
    let builder = builder.add_root_certificate(
        reqwest::Certificate::from_der(include_bytes!("../e2e-test-ca/ca.der"))
            .expect("e2e test CA is valid DER"),
    );
    builder
}
