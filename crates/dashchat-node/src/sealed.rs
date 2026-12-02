//! Payloads encrypted to a single device, for topics that are not spaces.

use std::marker::PhantomData;

use p2panda::SigningKey;
use p2panda_encryption::crypto::hpke::{HpkeCiphertext, HpkeError, hpke_open, hpke_seal};
use p2panda_encryption::crypto::x25519;
use serde::{Deserialize, Serialize};

use crate::{Cbor, DeviceId, TopicId};

const SEAL_DOMAIN: &[u8] = b"dashchat/sealed/v1";

#[derive(Debug, thiserror::Error)]
pub enum SealError {
    #[error("recipient device id is not a valid encryption key")]
    InvalidRecipient,
    #[error("failed to encode the plaintext: {0}")]
    Encode(#[from] p2panda_core::cbor::EncodeError),
    #[error("failed to decode the plaintext: {0}")]
    Decode(#[from] p2panda_core::cbor::DecodeError),
    #[error(transparent)]
    Hpke(#[from] HpkeError),
}

/// Where a [`Sealed`] value travels: the topic it is published to, the device
/// that authors the operation carrying it, and the only device able to read it.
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
}

/// A `T` encrypted to one device's key. Anyone else, the sender included,
/// sees only the ciphertext.
#[derive(Serialize, Deserialize)]
#[serde(transparent, bound = "")]
pub struct Sealed<T> {
    ciphertext: HpkeCiphertext,
    #[serde(skip)]
    plaintext: PhantomData<fn() -> T>,
}

impl<T: Cbor> Sealed<T> {
    pub fn seal(plaintext: &T, context: &SealContext) -> Result<Self, SealError> {
        let ciphertext = hpke_seal(
            &encryption_public_key(&context.recipient)?,
            Some(&context.info()),
            None,
            &plaintext.as_bytes()?,
        )?;
        Ok(Self {
            ciphertext,
            plaintext: PhantomData,
        })
    }

    /// Decrypt with the recipient's device key. `topic` and `sender` are those
    /// of the operation that carried this value.
    pub fn decode(
        &self,
        recipient_key: &SigningKey,
        topic: TopicId,
        sender: DeviceId,
    ) -> Result<T, SealError> {
        let context = SealContext {
            topic,
            sender,
            recipient: DeviceId::from(recipient_key.verifying_key()),
        };
        let plaintext = hpke_open(
            &self.ciphertext,
            &encryption_secret_key(recipient_key),
            Some(&context.info()),
            None,
        )?;
        Ok(T::from_bytes(&plaintext)?)
    }
}

fn encryption_public_key(device_id: &DeviceId) -> Result<x25519::PublicKey, SealError> {
    let key = ed25519_dalek::VerifyingKey::from_bytes(device_id.as_bytes())
        .map_err(|_| SealError::InvalidRecipient)?;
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
            ciphertext: self.ciphertext.clone(),
            plaintext: PhantomData,
        }
    }
}

impl<T> PartialEq for Sealed<T> {
    fn eq(&self, other: &Self) -> bool {
        self.ciphertext == other.ciphertext
    }
}

impl<T> Eq for Sealed<T> {}

impl<T> std::fmt::Debug for Sealed<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Sealed<{}>({} bytes)",
            std::any::type_name::<T>(),
            self.ciphertext.ciphertext.len()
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

    #[test]
    fn only_the_recipient_decodes() {
        let (alice, bobbi, carol) = (
            SigningKey::generate(),
            SigningKey::generate(),
            SigningKey::generate(),
        );
        let context = SealContext {
            topic: topic(),
            sender: device(&alice),
            recipient: device(&bobbi),
        };
        let note = Note("hello".into());
        let sealed = Sealed::seal(&note, &context).unwrap();

        assert_eq!(
            sealed
                .decode(&bobbi, context.topic, context.sender)
                .unwrap(),
            note
        );
        assert!(
            sealed
                .decode(&carol, context.topic, context.sender)
                .is_err()
        );
        assert!(
            sealed
                .decode(&alice, context.topic, context.sender)
                .is_err()
        );
    }

    #[test]
    fn does_not_decode_under_another_topic_or_sender() {
        let (alice, bobbi, mallory) = (
            SigningKey::generate(),
            SigningKey::generate(),
            SigningKey::generate(),
        );
        let context = SealContext {
            topic: topic(),
            sender: device(&alice),
            recipient: device(&bobbi),
        };
        let sealed = Sealed::seal(&Note("hello".into()), &context).unwrap();

        assert!(sealed.decode(&bobbi, topic(), context.sender).is_err());
        assert!(
            sealed
                .decode(&bobbi, context.topic, device(&mallory))
                .is_err()
        );
    }

    #[test]
    fn survives_the_wire() {
        let (alice, bobbi) = (SigningKey::generate(), SigningKey::generate());
        let context = SealContext {
            topic: topic(),
            sender: device(&alice),
            recipient: device(&bobbi),
        };
        let note = Note("hello".into());
        let sealed = Sealed::seal(&note, &context).unwrap();

        let bytes = p2panda_core::cbor::encode_cbor(&sealed).unwrap();
        let received: Sealed<Note> = p2panda_core::cbor::decode_cbor(bytes.as_slice()).unwrap();

        assert_eq!(received, sealed);
        assert_eq!(
            received
                .decode(&bobbi, context.topic, context.sender)
                .unwrap(),
            note
        );
    }
}
