use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};

use crate::AppState;

#[derive(Serialize, Deserialize)]
pub struct UploadBlobResponse {
    /// The hash the uploaded bytes hash to, so the client can confirm the
    /// mailbox stored what it intended.
    pub hash: iroh_blobs::Hash,
}

#[derive(Serialize, Deserialize)]
pub struct BlobStoredResponse {
    /// Whether the mailbox currently has this blob stored.
    pub stored: bool,
}

/// Handle `GET /blobs/:hash/stored`: read-only check whether the mailbox has
/// already stored the given blob.
pub async fn query_blob_stored(
    State(state): State<AppState>,
    Path(hash): Path<iroh_blobs::Hash>,
) -> Json<BlobStoredResponse> {
    let stored = state.blob_sync.blobs.has(hash).await.unwrap_or(false);
    Json(BlobStoredResponse { stored })
}

/// Handle `POST /blobs/upload`: store the raw blob bytes in the request body and
/// return the hash they hash to. Uploads past the 16 MiB blob cap are rejected —
/// the same limit the iroh-push path enforces.
pub async fn upload_blob(
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Json<UploadBlobResponse>, (StatusCode, String)> {
    // An oversized blob is undeliverable receiver-side (`download_capped`
    // refuses it), so retaining it would only serve an abusive sender.
    if body.len() as u64 > dashchat_utils::blob_sync::MAX_BLOB_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "blob exceeds the {} byte cap",
                dashchat_utils::blob_sync::MAX_BLOB_BYTES
            ),
        ));
    }
    let hash = state
        .blob_sync
        .store_pushed_blob(body)
        .await
        .map_err(|err| (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    Ok(Json(UploadBlobResponse { hash }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pushed_blob_is_stored_under_its_hash() {
        let dir = tempfile::tempdir().unwrap();
        let key = iroh::SecretKey::generate();
        let blob_sync = crate::BlobSync::new(
            key,
            dir.path().to_path_buf(),
            None,
            *dashchat_utils::NETWORK_ID,
        )
        .await
        .unwrap();

        let data = bytes::Bytes::from_static(b"pushed blob contents");
        let stored = blob_sync.store_pushed_blob(data.clone()).await.unwrap();

        assert_eq!(stored, iroh_blobs::Hash::new(&data));
        assert!(blob_sync.blobs.has(stored).await.unwrap());
    }

    #[tokio::test]
    async fn query_blob_stored_reports_true_after_upload_and_false_before() {
        let (server, _tmp) = crate::test_utils::create_test_server().await;
        let data = bytes::Bytes::from_static(b"probed blob");
        let hash = iroh_blobs::Hash::new(&data);

        let before = server.get(&format!("/blobs/{hash}/stored")).await;
        before.assert_status_ok();
        assert!(!before.json::<BlobStoredResponse>().stored);

        server
            .post("/blobs/upload")
            .bytes(data)
            .await
            .assert_status_ok();

        let after = server.get(&format!("/blobs/{hash}/stored")).await;
        after.assert_status_ok();
        assert!(after.json::<BlobStoredResponse>().stored);
    }

    #[tokio::test]
    async fn upload_at_the_blob_cap_is_stored() {
        let (server, _tmp) = crate::test_utils::create_test_server().await;
        let body = vec![7u8; dashchat_utils::blob_sync::MAX_BLOB_BYTES as usize];
        let expected = iroh_blobs::Hash::new(&body);
        let response = server.post("/blobs/upload").bytes(body.into()).await;
        response.assert_status_ok();
        assert_eq!(response.json::<UploadBlobResponse>().hash, expected);
    }

    #[tokio::test]
    async fn upload_over_the_blob_cap_is_rejected() {
        let (server, _tmp) = crate::test_utils::create_test_server().await;
        let body = vec![7u8; dashchat_utils::blob_sync::MAX_BLOB_BYTES as usize + 1];
        let response = server.post("/blobs/upload").bytes(body.into()).await;
        response.assert_status(StatusCode::PAYLOAD_TOO_LARGE);
    }
}
