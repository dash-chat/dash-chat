use std::fmt;
use std::ops::Deref;

use serde::{Deserialize, Serialize};

/// Private content that must not reach a log line: `Debug` prints `Secret(..)`
/// and there is no `Display`, so any struct holding one logs it redacted.
/// Serialization is transparent, because the value still has to travel in
/// encrypted bodies, the local store and to our own frontend.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret<T>(T);

impl<T> Secret<T> {
    pub fn new(value: T) -> Self {
        Self(value)
    }

    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> Deref for Secret<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> From<T> for Secret<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl From<&str> for Secret<String> {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

#[cfg(test)]
mod tests {
    use p2panda_core::cbor::{decode_cbor, encode_cbor};

    use super::*;

    #[test]
    fn debug_hides_the_value() {
        let secret = Secret::new("hunter2".to_string());
        assert_eq!(format!("{secret:?}"), "Secret(..)");
        assert_eq!(format!("{:?}", Some(secret)), "Some(Secret(..))");
    }

    #[test]
    fn encodes_as_the_bare_value() {
        let secret = Secret::new("hello".to_string());
        let bytes = encode_cbor(&secret).unwrap();
        assert_eq!(bytes, encode_cbor(&"hello".to_string()).unwrap());
        let decoded: Secret<String> = decode_cbor(bytes.as_slice()).unwrap();
        assert_eq!(decoded, secret);
        assert_eq!(
            serde_json::to_value(&secret).unwrap(),
            serde_json::json!("hello")
        );
    }
}
