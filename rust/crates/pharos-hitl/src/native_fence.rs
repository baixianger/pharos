//! State machine for a single, owner-visible native interaction.
//!
//! This is not a persistence layer: callers must save each transition together
//! with the card before invoking the provider and must serialize all writers.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Delivery {
    Pending,
    Dispatching,
    SentUnconfirmed,
    Acknowledged,
    Uncertain,
    Withdrawn,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeFence {
    pub revision: u64,
    pub fingerprint: String,
    pub operation_id: Option<String>,
    pub decision_fingerprint: Option<String>,
    pub delivery: Delivery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FenceError {
    Stale,
    InvalidOperation,
    AlreadyDecided,
    OperationConflict,
}

impl NativeFence {
    /// Hash canonical JSON serialized from an explicit, versioned card binding.
    /// Callers must include the session, native generation, visible card and expiry.
    pub fn fingerprint(binding: &impl Serialize) -> Result<String, serde_json::Error> {
        let bytes = serde_json::to_vec(binding)?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    pub fn new(fingerprint: String) -> Self {
        Self {
            revision: 1,
            fingerprint,
            operation_id: None,
            decision_fingerprint: None,
            delivery: Delivery::Pending,
        }
    }

    /// Refresh invalidates previously displayed revisions. Decided interactions
    /// cannot be recycled into a different provider request.
    pub fn refresh(&mut self, fingerprint: String) -> Result<(), FenceError> {
        if self.delivery != Delivery::Pending {
            return Err(FenceError::AlreadyDecided);
        }
        if self.fingerprint != fingerprint {
            self.revision = self.revision.checked_add(1).ok_or(FenceError::Stale)?;
            self.fingerprint = fingerprint;
        }
        Ok(())
    }

    /// Returns false for a matching replay, which must never re-dispatch.
    pub fn begin(
        &mut self,
        revision: u64,
        fingerprint: &str,
        operation: &str,
        decision: &str,
        unexpired: bool,
    ) -> Result<bool, FenceError> {
        if operation.trim().is_empty() || decision.is_empty() {
            return Err(FenceError::InvalidOperation);
        }
        if !unexpired || self.revision != revision || self.fingerprint != fingerprint {
            return Err(FenceError::Stale);
        }
        if let Some(existing) = &self.operation_id {
            return if existing == operation
                && self.decision_fingerprint.as_deref() == Some(decision)
            {
                Ok(false)
            } else {
                Err(FenceError::OperationConflict)
            };
        }
        if self.delivery != Delivery::Pending {
            return Err(FenceError::AlreadyDecided);
        }
        self.operation_id = Some(operation.to_owned());
        self.decision_fingerprint = Some(decision.to_owned());
        self.delivery = Delivery::Dispatching;
        Ok(true)
    }

    pub fn finish(&mut self, operation: &str, delivery: Delivery) -> Result<(), FenceError> {
        if self.operation_id.as_deref() != Some(operation) || self.delivery != Delivery::Dispatching
        {
            return Err(FenceError::OperationConflict);
        }
        if !matches!(
            delivery,
            Delivery::SentUnconfirmed
                | Delivery::Acknowledged
                | Delivery::Uncertain
                | Delivery::Withdrawn
        ) {
            return Err(FenceError::InvalidOperation);
        }
        self.delivery = delivery;
        Ok(())
    }

    /// Only a proven pre-send failure permits rollback, fenced to this operation.
    pub fn rollback_pre_send(&mut self, operation: &str) -> Result<(), FenceError> {
        if self.operation_id.as_deref() != Some(operation) || self.delivery != Delivery::Dispatching
        {
            return Err(FenceError::OperationConflict);
        }
        self.operation_id = None;
        self.decision_fingerprint = None;
        self.delivery = Delivery::Pending;
        Ok(())
    }

    pub fn recover(&mut self) {
        if self.delivery == Delivery::Dispatching {
            self.delivery = Delivery::Uncertain;
        }
    }

    /// Upgrade only when a later provider confirmation is correlated to the
    /// same operation; never infer confirmation from a local write.
    pub fn confirm(&mut self, operation: &str) -> Result<(), FenceError> {
        if self.operation_id.as_deref() != Some(operation)
            || !matches!(
                self.delivery,
                Delivery::SentUnconfirmed | Delivery::Uncertain
            )
        {
            return Err(FenceError::OperationConflict);
        }
        self.delivery = Delivery::Acknowledged;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_refresh_and_uncertain_replay_never_dispatch() {
        let mut fence = NativeFence::new("old".into());
        fence.refresh("new".into()).unwrap();
        assert_eq!(
            fence.begin(1, "old", "op", "yes", true),
            Err(FenceError::Stale)
        );
        assert_eq!(fence.begin(2, "new", "op", "yes", true), Ok(true));
        fence.recover();
        assert_eq!(fence.begin(2, "new", "op", "yes", true), Ok(false));
        assert_eq!(
            fence.begin(2, "new", "other", "yes", true),
            Err(FenceError::OperationConflict)
        );
        assert_eq!(
            fence.rollback_pre_send("op"),
            Err(FenceError::OperationConflict)
        );
    }
    #[test]
    fn presend_rollback_is_operation_fenced() {
        let mut fence = NativeFence::new("card".into());
        assert_eq!(
            fence.begin(1, "card", "a", "yes", false),
            Err(FenceError::Stale)
        );
        fence.begin(1, "card", "a", "yes", true).unwrap();
        assert_eq!(
            fence.rollback_pre_send("b"),
            Err(FenceError::OperationConflict)
        );
        fence.rollback_pre_send("a").unwrap();
        fence.begin(1, "card", "b", "no", true).unwrap();
        fence.finish("b", Delivery::SentUnconfirmed).unwrap();
        assert_eq!(fence.begin(1, "card", "b", "no", true), Ok(false));
        assert_eq!(
            fence.refresh("replacement".into()),
            Err(FenceError::AlreadyDecided)
        );
    }
    #[test]
    fn cancelled_operation_cannot_overwrite_terminal_or_replacement() {
        let mut finished = NativeFence::new("card".into());
        finished.begin(1, "card", "first", "yes", true).unwrap();
        finished.finish("first", Delivery::Acknowledged).unwrap();
        assert_eq!(finished.finish("first", Delivery::Uncertain), Err(FenceError::OperationConflict));
        assert_eq!(finished.delivery, Delivery::Acknowledged);
        let mut replaced = NativeFence::new("card".into());
        replaced.begin(1, "card", "first", "yes", true).unwrap();
        replaced.rollback_pre_send("first").unwrap();
        replaced.refresh("replacement".into()).unwrap();
        replaced.begin(2, "replacement", "second", "no", true).unwrap();
        assert_eq!(replaced.finish("first", Delivery::Uncertain), Err(FenceError::OperationConflict));
        assert_eq!(replaced.operation_id.as_deref(), Some("second"));
        assert_eq!(replaced.delivery, Delivery::Dispatching);
        replaced.finish("second", Delivery::SentUnconfirmed).unwrap();
        assert_eq!(replaced.delivery, Delivery::SentUnconfirmed);
    }

}
