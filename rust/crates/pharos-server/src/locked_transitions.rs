//! Fixed SQL transitions, called only after the enclosing authority transaction
//! has locked and revalidated the exact credential, session and grant. This
//! module is not an authorization boundary or a public SQL interface.
use super::{stmt, HitlError, HitlState, ReceiptStatus};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DatabaseTransaction, Value};

// Private witness must be constructed only by the transaction's live authority
// validation. Its fields are derived from locked rows, never caller-supplied.
pub(super) struct LockedCommand {
    tenant: String,
    node: String,
    operation: String,
    epoch: i64,
    state: HitlState,
}

impl LockedCommand {
    pub(super) fn from_locked_rows(
        tenant: String,
        node: String,
        operation: String,
        epoch: i64,
        state: HitlState,
    ) -> Self {
        Self {
            tenant,
            node,
            operation,
            epoch,
            state,
        }
    }
}

pub(super) async fn start(
    tx: &DatabaseTransaction,
    command: &LockedCommand,
) -> Result<(), HitlError> {
    if command.state != HitlState::Leased {
        return Err(HitlError::Conflict);
    }
    let result = tx.execute_raw(stmt("UPDATE pharos_node_hitl.commands SET state='started', answer_json=NULL WHERE tenant=$1 AND node=$2 AND operation=$3 AND epoch=$4 AND state='leased' AND lease_until>clock_timestamp() AND expires_at>clock_timestamp()", vec![Value::from(command.tenant.clone()), Value::from(command.node.clone()), Value::from(command.operation.clone()), Value::from(command.epoch)])).await.map_err(|_| HitlError::Unavailable)?;
    if result.rows_affected() != 1 {
        return Err(HitlError::Conflict);
    }
    Ok(())
}

pub(super) async fn receipt(
    tx: &DatabaseTransaction,
    command: &LockedCommand,
    receipt: ReceiptStatus,
) -> Result<(), HitlError> {
    let desired = super::receipt_transition(command.state, receipt)?;
    let result = tx.execute_raw(stmt("UPDATE pharos_node_hitl.commands SET state=$1, answer_json=NULL WHERE tenant=$2 AND node=$3 AND operation=$4 AND epoch=$5 AND state=$6", vec![Value::from(desired.as_str().to_owned()), Value::from(command.tenant.clone()), Value::from(command.node.clone()), Value::from(command.operation.clone()), Value::from(command.epoch), Value::from(command.state.as_str().to_owned())])).await.map_err(|_| HitlError::Unavailable)?;
    if result.rows_affected() != 1 {
        return Err(HitlError::Conflict);
    }
    Ok(())
}

// Caller must have locked this exact queued row after all authority locks. The
// answer remains in the transaction and must not be returned until commit.
pub(super) async fn claim(
    tx: &DatabaseTransaction,
    command: &LockedCommand,
) -> Result<(i64, i64), HitlError> {
    if command.state != HitlState::Queued {
        return Err(HitlError::Conflict);
    }
    let next = command.epoch.checked_add(1).ok_or(HitlError::Unavailable)?;
    let row = tx.query_one_raw(stmt("UPDATE pharos_node_hitl.commands SET state='leased', epoch=$1, lease_until=LEAST(expires_at, clock_timestamp() + interval '60 seconds') WHERE tenant=$2 AND node=$3 AND operation=$4 AND epoch=$5 AND state='queued' AND answer_json IS NOT NULL AND expires_at>clock_timestamp() RETURNING extract(epoch FROM lease_until)::bigint AS lease_ms", vec![Value::from(next), Value::from(command.tenant.clone()), Value::from(command.node.clone()), Value::from(command.operation.clone()), Value::from(command.epoch)])).await.map_err(|_| HitlError::Unavailable)?.ok_or(HitlError::Conflict)?;
    let lease_ms: i64 = row
        .try_get("", "lease_ms")
        .map_err(|_| HitlError::Unavailable)?;
    Ok((next, lease_ms))
}
