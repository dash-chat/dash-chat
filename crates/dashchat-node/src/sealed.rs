//! Payloads encrypted between two devices, for topics that are not spaces.

use std::marker::PhantomData;

use p2panda::SigningKey;
use p2panda_encryption::crypto::hkdf::{HkdfError, hkdf};
use p2panda_encryption::crypto::x25519::{self, X25519Error};
use p2panda_encryption::crypto::xchacha20::{
    XAeadError, XAeadKey, XAeadNonce, x_aead_decrypt, x_aead_encrypt,
};
use p2panda_encryption::crypto::{Rng, RngError};
use serde::{Deserialize, Serialize};

use crate::{Cbor, DeviceId, TopicId};

const SEAL_DOMAIN: &[u8] = b"dashchat/sealed/v1";

#[derive(Debug, thiserror::Error)]
pub enum SealError {
    #[error("device id is not a valid encryption key")]
    InvalidDevice,
    #[error("the key belongs to neither the sender nor the recipient")]
    NotAParty,
    #[error("failed to encode the plaintext: {0}")]
    Encode(#[from] p2panda_core::cbor::EncodeError),
    #[error("failed to decode the plaintext: {0}")]
    Decode(#[from] p2panda_core::cbor::DecodeError),
    #[error(transparent)]
    Agreement(#[from] X25519Error),
    #[error(transparent)]
    Hkdf(#[from] HkdfError),
    #[error(transparent)]
    Rng(#[from] RngError),
    #[error(transparent)]
    Aead(#[from] XAeadError),
}

/// Where a [`Sealed`] value travels: the topic it is published to, the device
/// that authors the operation carrying it, and the device it is addressed to.
///
/// A sealed value only opens under the context it was sealed with, so it can't
/// be replayed onto another topic or republished under another author.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SealContext {
    pub topic: TopicId,
    pub sender: DeviceId,
    pub recipient: DeviceId,
}

impl SealContext {
    fn info(&self) -> Vec<u8> {
        [
            SEAL_DOMAIN,
            self.topic.as_bytes(),
            self.sender.as_bytes(),
            self.recipient.as_bytes(),
        ]
        .concat()
    }

    /// The other party, as seen by `device`.
    fn peer_of(&self, device: DeviceId) -> Result<DeviceId, SealError> {
        if device == self.sender {
            Ok(self.recipient)
        } else if device == self.recipient {
            Ok(self.sender)
        } else {
            Err(SealError::NotAParty)
        }
    }

    /// The key only the sender and the recipient can derive, each from its
    /// own device key and the other's device id.
    fn key(&self, device_key: &SigningKey) -> Result<XAeadKey, SealError> {
        let peer = self.peer_of(DeviceId::from(device_key.verifying_key()))?;
        let shared_secret = encryption_secret_key(device_key)
            .calculate_agreement(&encryption_public_key(&peer)?)?;
        Ok(hkdf(&[], &shared_secret, Some(&self.info()))?)
    }
}

/// A `T` encrypted between two devices. Its sender and its recipient can
/// both open it; anyone else sees only the ciphertext.
#[derive(Serialize, Deserialize)]
#[serde(bound = "")]
pub struct Sealed<T> {
    #[serde(with = "serde_bytes")]
    nonce: XAeadNonce,
    #[serde(with = "serde_bytes")]
    ciphertext: Vec<u8>,
    #[serde(skip)]
    plaintext: PhantomData<fn() -> T>,
}

impl<T: Cbor> Sealed<T> {
    /// Encrypt with the sender's device key.
    pub fn seal(
        plaintext: &T,
        sender_key: &SigningKey,
        context: &SealContext,
    ) -> Result<Self, SealError> {
        let nonce: XAeadNonce = Rng::default().random_array()?;
        let ciphertext = x_aead_encrypt(
            &context.key(sender_key)?,
            &plaintext.as_bytes()?,
            nonce,
            Some(&context.info()),
        )?;
        Ok(Self {
            nonce,
            ciphertext,
            plaintext: PhantomData,
        })
    }

    /// Decrypt with the device key of either party named in `context`, which
    /// describes the operation that carried this value.
    pub fn open(&self, device_key: &SigningKey, context: &SealContext) -> Result<T, SealError> {
        let plaintext = x_aead_decrypt(
            &context.key(device_key)?,
            &self.ciphertext,
            self.nonce,
            Some(&context.info()),
        )?;
        Ok(T::from_bytes(&plaintext)?)
    }
}

fn encryption_public_key(device_id: &DeviceId) -> Result<x25519::PublicKey, SealError> {
    let key = ed25519_dalek::VerifyingKey::from_bytes(device_id.as_bytes())
        .map_err(|_| SealError::InvalidDevice)?;
    Ok(x25519::PublicKey::from_bytes(
        key.to_montgomery().to_bytes(),
    ))
}

fn encryption_secret_key(device_key: &SigningKey) -> x25519::SecretKey {
    let key = ed25519_dalek::SigningKey::from_bytes(device_key.as_bytes());
    x25519::SecretKey::from_bytes(key.to_scalar_bytes())
}

impl<T> Clone for Sealed<T> {
    fn clone(&self) -> Self {
        Self {
            nonce: self.nonce,
            ciphertext: self.ciphertext.clone(),
            plaintext: PhantomData,
        }
    }
}

impl<T> PartialEq for Sealed<T> {
    fn eq(&self, other: &Self) -> bool {
        self.nonce == other.nonce && self.ciphertext == other.ciphertext
    }
}

impl<T> Eq for Sealed<T> {}

impl<T> std::fmt::Debug for Sealed<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Sealed<{}>({} bytes)",
            std::any::type_name::<T>(),
            self.ciphertext.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Topic;
    use crate::topic::kind;

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    struct Note(String);
    impl Cbor for Note {}

    fn device(key: &SigningKey) -> DeviceId {
        DeviceId::from(key.verifying_key())
    }

    fn topic() -> TopicId {
        Topic::<kind::Inbox>::inbox().into()
    }

    fn context(sender: &SigningKey, recipient: &SigningKey) -> SealContext {
        SealContext {
            topic: topic(),
            sender: device(sender),
            recipient: device(recipient),
        }
    }

    #[test]
    fn only_the_sender_and_the_recipient_open() {
        let (alice, bobbi, carol) = (
            SigningKey::generate(),
            SigningKey::generate(),
            SigningKey::generate(),
        );
        let context = context(&alice, &bobbi);
        let note = Note("hello".into());
        let sealed = Sealed::seal(&note, &alice, &context).unwrap();

        assert_eq!(sealed.open(&bobbi, &context).unwrap(), note);
        assert_eq!(sealed.open(&alice, &context).unwrap(), note);
        assert!(matches!(
            sealed.open(&carol, &context),
            Err(SealError::NotAParty)
        ));
    }

    #[test]
    fn only_the_sender_seals() {
        let (alice, bobbi, mallory) = (
            SigningKey::generate(),
            SigningKey::generate(),
            SigningKey::generate(),
        );
        let context = context(&alice, &bobbi);

        assert!(matches!(
            Sealed::seal(&Note("hello".into()), &mallory, &context),
            Err(SealError::NotAParty)
        ));
    }

    #[test]
    fn does_not_open_under_another_topic_sender_or_recipient() {
        let (alice, bobbi, mallory) = (
            SigningKey::generate(),
            SigningKey::generate(),
            SigningKey::generate(),
        );
        let context = context(&alice, &bobbi);
        let sealed = Sealed::seal(&Note("hello".into()), &alice, &context).unwrap();

        let other_topic = SealContext {
            topic: topic(),
            ..context
        };
        let other_sender = SealContext {
            sender: device(&mallory),
            ..context
        };
        let other_recipient = SealContext {
            recipient: device(&mallory),
            ..context
        };
        let reversed = SealContext {
            sender: context.recipient,
            recipient: context.sender,
            ..context
        };
        assert!(sealed.open(&bobbi, &other_topic).is_err());
        assert!(sealed.open(&bobbi, &other_sender).is_err());
        assert!(sealed.open(&alice, &other_recipient).is_err());
        assert!(sealed.open(&bobbi, &reversed).is_err());
    }

    #[test]
    fn sealing_twice_gives_different_ciphertexts() {
        let (alice, bobbi) = (SigningKey::generate(), SigningKey::generate());
        let context = context(&alice, &bobbi);
        let note = Note("hello".into());

        assert_ne!(
            Sealed::seal(&note, &alice, &context).unwrap(),
            Sealed::seal(&note, &alice, &context).unwrap()
        );
    }

    #[test]
    fn survives_the_wire() {
        let (alice, bobbi) = (SigningKey::generate(), SigningKey::generate());
        let context = context(&alice, &bobbi);
        let note = Note("hello".into());
        let sealed = Sealed::seal(&note, &alice, &context).unwrap();

        let bytes = p2panda_core::cbor::encode_cbor(&sealed).unwrap();
        let received: Sealed<Note> = p2panda_core::cbor::decode_cbor(bytes.as_slice()).unwrap();

        assert_eq!(received, sealed);
        assert_eq!(received.open(&bobbi, &context).unwrap(), note);
    }
}
