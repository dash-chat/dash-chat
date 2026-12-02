use p2panda_core::cbor::EncodeError;
use serde::{Deserialize, Serialize};
use serde_repr::{Deserialize_repr, Serialize_repr};

use crate::{Cbor, DeviceId, Payload};

/// Identifies the function that produced the digest of an [`OpReference`].
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize_repr, Deserialize_repr,
)]
#[repr(u8)]
pub enum HashFnId {
    /// BLAKE3 over an operation's author, timestamp and plaintext payload,
    /// see [`OpReference::content_v1`].
    ContentV1 = 1,
}

/// A reference to an operation which, unlike the operation's hash, still
/// names it after it is republished into another log: the digest covers
/// nothing that depends on the log an operation sits in.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OpReference {
    pub hash_fn: HashFnId,
    #[serde(with = "serde_bytes")]
    pub digest: Vec<u8>,
}

// Hex, so that log redaction catches the digest as it does any other hash.
impl std::fmt::Debug for OpReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}:{}", self.hash_fn, hex::encode(&self.digest))
    }
}

impl OpReference {
    /// `timestamp` is the operation's header timestamp. The payload is hashed
    /// in its CBOR encoding, which author and recipients both derive from the
    /// decoded payload: a recipient never holds the author's own bytes.
    pub fn content_v1(
        author: DeviceId,
        timestamp: u64,
        payload: &Payload,
    ) -> Result<Self, EncodeError> {
        let mut hasher = blake3::Hasher::new_derive_key("dashchat op reference content v1");
        hasher.update(author.as_bytes());
        hasher.update(&timestamp.to_be_bytes());
        hasher.update(&payload.as_bytes()?);
        Ok(Self {
            hash_fn: HashFnId::ContentV1,
            digest: hasher.finalize().as_bytes().to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use p2panda_core::cbor::{decode_cbor, encode_cbor};

    use super::*;
    use crate::{ChatPayload, Profile};

    fn device(n: u8) -> DeviceId {
        DeviceId::from(p2panda::SigningKey::from_bytes(&[n; 32]).verifying_key())
    }

    fn payload(name: &str) -> Payload {
        Payload::Chat(ChatPayload::SetProfile(Profile {
            name: name.to_string(),
            surname: None,
            avatar: None,
            about: None,
        }))
    }

    fn reference(author: u8, timestamp: u64, name: &str) -> OpReference {
        OpReference::content_v1(device(author), timestamp, &payload(name)).unwrap()
    }

    #[test]
    fn content_v1_is_deterministic() {
        assert_eq!(reference(1, 1000, "hello"), reference(1, 1000, "hello"));
    }

    #[test]
    fn content_v1_covers_author_timestamp_and_payload() {
        assert_ne!(reference(1, 1000, "hello"), reference(2, 1000, "hello"));
        assert_ne!(reference(1, 1000, "hello"), reference(1, 1001, "hello"));
        assert_ne!(reference(1, 1000, "hello"), reference(1, 1000, "hullo"));
    }

    #[test]
    fn survives_a_cbor_round_trip() {
        let reference = reference(1, 1000, "hello");
        let bytes = encode_cbor(&reference).unwrap();
        let decoded: OpReference = decode_cbor(bytes.as_slice()).unwrap();
        assert_eq!(decoded, reference);
    }

    #[test]
    fn an_unknown_hash_fn_does_not_decode() {
        #[derive(Serialize)]
        struct Unknown {
            hash_fn: u8,
            #[serde(with = "serde_bytes")]
            digest: Vec<u8>,
        }
        let bytes = encode_cbor(&Unknown {
            hash_fn: 200,
            digest: vec![0; 32],
        })
        .unwrap();
        assert!(decode_cbor::<OpReference, _>(bytes.as_slice()).is_err());
    }
}
