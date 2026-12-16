//! Values that prove a check ran. Only the projection builds them, so an
//! effect that takes one as an argument can't be reached without the check.
//! They go stale (a contact is accepted, then blocked), so they are borrowed
//! while one operation is processed and never stored.

use crate::DeviceId;

/// Proof that the contact request between us and `peer` was accepted.
pub struct AcceptedContact {
    peer: DeviceId,
}

impl AcceptedContact {
    pub(super) fn new(peer: DeviceId) -> Self {
        Self { peer }
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn testing(peer: DeviceId) -> Self {
        Self { peer }
    }

    pub fn peer(&self) -> DeviceId {
        self.peer
    }
}
