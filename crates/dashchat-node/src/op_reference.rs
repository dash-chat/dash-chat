use serde::{Deserialize, Serialize};
use serde_repr::{Deserialize_repr, Serialize_repr};

use crate::DeviceId;
use crate::{Cbor, ChatPayload};

/// Identifies the function that produced the digest of an [`OpReference`].
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize_repr, Deserialize_repr,
)]
#[repr(u8)]
pub enum HashFnId {
    /// The operation's own hash. Never published: it names a stored
    /// operation whose payload does not decrypt, which no content digest
    /// can be computed for.
    OpHash = 0,
    /// BLAKE3 over an operation's author, timestamp and plaintext payload,
    /// see [`OpReference::content_v1`].
    ContentV1 = 1,
}

impl TryFrom<u8> for HashFnId {
    type Error = anyhow::Error;

    fn try_from(id: u8) -> anyhow::Result<Self> {
        match id {
            0 => Ok(Self::OpHash),
            1 => Ok(Self::ContentV1),
            _ => Err(anyhow::anyhow!("unknown hash function id {id}")),
        }
    }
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
    /// The hash function id followed by the digest. The same reference
    /// always gives the same bytes, so stores can compare them directly.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = vec![self.hash_fn as u8];
        bytes.extend_from_slice(&self.digest);
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> anyhow::Result<Self> {
        let (hash_fn, digest) = bytes
            .split_first()
            .ok_or_else(|| anyhow::anyhow!("an op reference cannot be empty"))?;
        Ok(Self {
            hash_fn: HashFnId::try_from(*hash_fn)?,
            digest: digest.to_vec(),
        })
    }

    /// The reference of the chat operation that carries `payload`. It covers
    /// the payload as it encodes, so it is the same in every log the
    /// operation is written to: a preaccept log and the chat's space alike.
    pub fn of_chat(
        author: DeviceId,
        timestamp: u64,
        payload: &ChatPayload,
    ) -> Result<Self, p2panda_core::cbor::EncodeError> {
        Ok(Self::content_v1(author, timestamp, &payload.as_bytes()?))
    }

    /// `timestamp` is the operation's header timestamp, and `plaintext` its
    /// payload as it encodes, before any encryption.
    pub fn content_v1(author: DeviceId, timestamp: u64, plaintext: &[u8]) -> Self {
        let mut hasher = blake3::Hasher::new_derive_key("dashchat op reference content v1");
        hasher.update(author.as_bytes());
        hasher.update(&timestamp.to_be_bytes());
        hasher.update(plaintext);
        Self {
            hash_fn: HashFnId::ContentV1,
            digest: hasher.finalize().as_bytes().to_vec(),
        }
    }
}

#[cfg(test)]
mod tests {
    use p2panda_core::cbor::{decode_cbor, encode_cbor};

    use super::*;

    fn device(n: u8) -> DeviceId {
        DeviceId::from(p2panda::SigningKey::from_bytes(&[n; 32]).verifying_key())
    }

    #[test]
    fn content_v1_is_deterministic() {
        assert_eq!(
            OpReference::content_v1(device(1), 1000, b"hello"),
            OpReference::content_v1(device(1), 1000, b"hello"),
        );
    }

    #[test]
    fn content_v1_covers_author_timestamp_and_plaintext() {
        let reference = OpReference::content_v1(device(1), 1000, b"hello");
        assert_ne!(
            reference,
            OpReference::content_v1(device(2), 1000, b"hello")
        );
        assert_ne!(
            reference,
            OpReference::content_v1(device(1), 1001, b"hello")
        );
        assert_ne!(
            reference,
            OpReference::content_v1(device(1), 1000, b"hullo")
        );
    }

    #[test]
    fn survives_a_cbor_round_trip() {
        let reference = OpReference::content_v1(device(1), 1000, b"hello");
        let bytes = encode_cbor(&reference).unwrap();
        let decoded: OpReference = decode_cbor(bytes.as_slice()).unwrap();
        assert_eq!(decoded, reference);
    }

    #[test]
    fn survives_a_bytes_round_trip() {
        let reference = OpReference::content_v1(device(1), 1000, b"hello");
        assert_eq!(
            OpReference::from_bytes(&reference.to_bytes()).unwrap(),
            reference
        );
        assert!(OpReference::from_bytes(&[]).is_err());
        assert!(OpReference::from_bytes(&[200, 1, 2]).is_err());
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
