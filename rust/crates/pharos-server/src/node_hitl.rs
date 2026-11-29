//! Unmounted private-authority candidate; checked open is deliberately gated.
use crate::nodes::{NodeDiscovery, NodeFenceError};
use crate::{identity::PgIdentityStore, TenantId};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait, Value,
};
use std::time::Duration;
#[path = "locked_transitions.rs"]
mod locked_transitions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitlError {
    InvalidCredential,
    Denied,
    Invalid,
    Conflict,
    Unavailable,
    UnknownCommit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptStatus {
    Acknowledged,
    SentUnconfirmed,
    Withdrawn,
    Rejected,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitlState {
    Queued,
    Leased,
    Started,
    Acknowledged,
    SentUnconfirmed,
    Withdrawn,
    Rejected,
    Unknown,
    Denied,
    Expired,
}
impl HitlState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Leased => "leased",
            Self::Started => "started",
            Self::Acknowledged => "acknowledged",
            Self::SentUnconfirmed => "sentUnconfirmed",
            Self::Withdrawn => "withdrawn",
            Self::Rejected => "rejected",
            Self::Unknown => "unknown",
            Self::Denied => "denied",
            Self::Expired => "expired",
        }
    }
}
impl ReceiptStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Acknowledged => "acknowledged",
            Self::SentUnconfirmed => "sentUnconfirmed",
            Self::Withdrawn => "withdrawn",
            Self::Rejected => "rejected",
            Self::Unknown => "unknown",
        }
    }
}
pub struct HitlStatus {
    pub state: HitlState,
    pub epoch: i64,
}
pub struct HitlLease {
    pub command: HitlCommand,
    pub epoch: i64,
    pub expires_at: i64,
}
// No Debug: answer_json may contain sensitive user data, although durable
// admission must reject secrets before constructing a database command.
pub struct HitlCommand {
    pub tenant: String,
    pub channel: String,
    pub node: String,
    pub session_ref: String,
    pub grant_id: String,
    pub grant_revision: i64,
    pub human: String,
    pub human_membership: String,
    pub kind: String,
    pub interaction: String,
    pub revision: i64,
    pub fingerprint: String,
    pub operation: String,
    pub expires_at: i64,
    pub answer_json: String,
}
pub struct PgNodeHitl {
    db: DatabaseConnection,
}
fn stmt(q: &str, v: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, q, v)
}
fn valid(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}
fn measured() -> bool {
    false
}
impl PgNodeHitl {
    pub async fn open(identity: &PgIdentityStore) -> Result<Self, HitlError> {
        if !measured() {
            return Err(HitlError::Unavailable);
        }
        let _ = identity; // Before opening: validate identity, control, Node, business,
                          // fixed HITL catalog/ACL/manifest and same-database nonce rendezvous.
        Err(HitlError::Unavailable)
    }
}

// This transition kernel does not establish authority. Callers must hold the
// checked credential, membership, grant and exact command locks first.
fn receipt_transition(current: HitlState, receipt: ReceiptStatus) -> Result<HitlState, HitlError> {
    let requested = match receipt {
        ReceiptStatus::Acknowledged => HitlState::Acknowledged,
        ReceiptStatus::SentUnconfirmed => HitlState::SentUnconfirmed,
        ReceiptStatus::Withdrawn => HitlState::Withdrawn,
        ReceiptStatus::Rejected => HitlState::Rejected,
        ReceiptStatus::Unknown => HitlState::Unknown,
    };
    if current == requested
        || matches!(
            current,
            HitlState::Started | HitlState::Unknown | HitlState::SentUnconfirmed
        )
    {
        Ok(requested)
    } else {
        Err(HitlError::Conflict)
    }
}

#[cfg(test)]
mod transition_tests {
    use super::*;
    #[test]
    fn receipt_replay_is_idempotent_and_terminal_cannot_be_overwritten() {
        assert_eq!(
            receipt_transition(HitlState::Started, ReceiptStatus::Acknowledged),
            Ok(HitlState::Acknowledged)
        );
        assert_eq!(
            receipt_transition(HitlState::Acknowledged, ReceiptStatus::Acknowledged),
            Ok(HitlState::Acknowledged)
        );
        assert_eq!(
            receipt_transition(HitlState::Acknowledged, ReceiptStatus::Rejected),
            Err(HitlError::Conflict)
        );
        assert_eq!(
            receipt_transition(HitlState::Queued, ReceiptStatus::Acknowledged),
            Err(HitlError::Conflict)
        );
        assert_eq!(
            receipt_transition(HitlState::Unknown, ReceiptStatus::Acknowledged),
            Ok(HitlState::Acknowledged)
        );
    }
    #[test]
    fn invalid_ids_and_unknown_states_fail_closed() {
        assert!(!valid(""));
        assert!(!valid("operation\nnext"));
        assert!(!valid(&"x".repeat(513)));
        assert_eq!(parse_state("invented"), Err(HitlError::Unavailable));
        assert_eq!(parse_state("unknown"), Ok(HitlState::Unknown));
    }
    #[test]
    fn terminal_receipts_cannot_change_outcome() {
        for terminal in [
            HitlState::Acknowledged,
            HitlState::Withdrawn,
            HitlState::Rejected,
        ] {
            for status in [
                ReceiptStatus::Acknowledged,
                ReceiptStatus::Withdrawn,
                ReceiptStatus::Rejected,
                ReceiptStatus::Unknown,
            ] {
                if terminal.as_str() != status.as_str() {
                    assert_eq!(
                        receipt_transition(terminal, status),
                        Err(HitlError::Conflict)
                    );
                }
            }
        }
    }
    #[test]
    fn unmeasured_catalog_keeps_open_gate_closed() {
        assert!(!measured());
    }
    #[test]
    fn receipt_wire_spelling_is_stable() {
        assert_eq!(ReceiptStatus::SentUnconfirmed.as_str(), "sentUnconfirmed");
        assert_eq!(HitlState::SentUnconfirmed.as_str(), "sentUnconfirmed");
    }
}

fn node_error(e: NodeFenceError) -> HitlError {
    match e {
        NodeFenceError::InvalidCredential => HitlError::InvalidCredential,
        NodeFenceError::Denied => HitlError::Denied,
        NodeFenceError::Unavailable => HitlError::Unavailable,
    }
}
fn parse_state(s: &str) -> Result<HitlState, HitlError> {
    match s {
        "queued" => Ok(HitlState::Queued),
        "leased" => Ok(HitlState::Leased),
        "started" => Ok(HitlState::Started),
        "acknowledged" => Ok(HitlState::Acknowledged),
        "sentUnconfirmed" => Ok(HitlState::SentUnconfirmed),
        "withdrawn" => Ok(HitlState::Withdrawn),
        "rejected" => Ok(HitlState::Rejected),
        "unknown" => Ok(HitlState::Unknown),
        "denied" => Ok(HitlState::Denied),
        "expired" => Ok(HitlState::Expired),
        _ => Err(HitlError::Unavailable),
    }
}
fn get<T: better_auth::seaorm::sea_orm::TryGetable>(
    r: &better_auth::seaorm::sea_orm::QueryResult,
    key: &str,
) -> Result<T, HitlError> {
    r.try_get("", key).map_err(|_| HitlError::Unavailable)
}

struct Candidate {
    command: HitlCommand,
    state: HitlState,
    epoch: i64,
}
fn candidate(r: &better_auth::seaorm::sea_orm::QueryResult) -> Result<Candidate, HitlError> {
    Ok(Candidate {
        state: parse_state(&get::<String>(r, "state")?)?,
        epoch: get(r, "epoch")?,
        command: HitlCommand {
            tenant: get(r, "tenant")?,
            channel: get(r, "channel")?,
            node: get(r, "node")?,
            session_ref: get(r, "session_ref")?,
            grant_id: get(r, "grant_id")?,
            grant_revision: get(r, "grant_revision")?,
            human: get(r, "human")?,
            human_membership: get(r, "human_membership")?,
            kind: get(r, "kind")?,
            interaction: get(r, "interaction")?,
            revision: get(r, "revision")?,
            fingerprint: get(r, "fingerprint")?,
            operation: get(r, "operation")?,
            expires_at: get(r, "expires_at")?,
            answer_json: get::<Option<String>>(r, "answer_json")?.unwrap_or_default(),
        },
    })
}
const SELECT_COMMAND: &str = "SELECT tenant,channel,node,session_ref,grant_id,grant_revision,human,human_membership,kind,interaction,revision,fingerprint,operation,extract(epoch FROM expires_at)::bigint AS expires_at,answer_json::text AS answer_json,state,epoch FROM pharos_node_hitl.commands WHERE tenant=$1 AND node=$2 AND (($3::text IS NULL AND state='queued' AND expires_at>clock_timestamp()) OR operation=$3) ORDER BY operation COLLATE \"C\" LIMIT 1";

impl PgNodeHitl {
    async fn operation(
        &self,
        tenant: &TenantId,
        bearer: &str,
        operation: Option<&str>,
        epoch: Option<i64>,
        action: Action,
    ) -> Result<Output, HitlError> {
        if operation.is_some_and(|s| !valid(s)) || epoch.is_some_and(|n| n <= 0) {
            return Err(HitlError::Invalid);
        }
        let discovery = tokio::time::timeout(
            Duration::from_secs(10),
            NodeDiscovery::discover(&self.db, tenant.as_str(), bearer),
        )
        .await
        .map_err(|_| HitlError::Unavailable)?
        .map_err(node_error)?;
        let tx = tokio::time::timeout(Duration::from_secs(10), self.db.begin())
            .await
            .map_err(|_| HitlError::Unavailable)?
            .map_err(|_| HitlError::Unavailable)?;
        let result=tokio::time::timeout(Duration::from_secs(30),async {
   tx.execute_raw(stmt("SET LOCAL lock_timeout = '5s'",vec![])).await.map_err(|_|HitlError::Unavailable)?;
   let witness=discovery.lock(&tx).await.map_err(node_error)?;
   let row=tx.query_one_raw(stmt(SELECT_COMMAND,vec![tenant.as_str().into(),witness.node().into(),operation.map(str::to_owned).into()])).await.map_err(|_|HitlError::Unavailable)?;
   let Some(row)=row else { return Ok(Output::None) };
   let initial=candidate(&row)?;
   if initial.command.human!=witness.principal() || initial.command.human_membership!=witness.membership() {return Err(HitlError::Denied)}
   crate::business::check_session_channel(&witness,&initial.command.session_ref,&initial.command.channel).await.map_err(|e| match e { crate::business::store::Error::Denied => HitlError::Denied, crate::business::store::Error::Invalid => HitlError::Invalid, _ => HitlError::Unavailable })?;
   let c=&initial.command;
   let grant=tx.query_one_raw(stmt("SELECT grant_id FROM pharos_node_hitl.grants WHERE tenant=$1 AND channel=$2 AND node=$3 AND grant_id=$4 AND revision=$5 AND session_ref=$6 AND owner_principal=$7 AND owner_member=$8 AND enabled AND can_answer AND server_durable AND expires_at>clock_timestamp() FOR SHARE",vec![c.tenant.clone().into(),c.channel.clone().into(),c.node.clone().into(),c.grant_id.clone().into(),c.grant_revision.into(),c.session_ref.clone().into(),c.human.clone().into(),c.human_membership.clone().into()])).await.map_err(|_|HitlError::Unavailable)?;
   if grant.is_none(){return Err(HitlError::Denied)}
   let sql=format!("{} FOR UPDATE",SELECT_COMMAND);
   let row=tx.query_one_raw(stmt(&sql,vec![tenant.as_str().into(),witness.node().into(),Some(c.operation.clone()).into()])).await.map_err(|_|HitlError::Unavailable)?.ok_or(HitlError::Conflict)?;
   let current=candidate(&row)?;
   // Re-evaluate grant expiry after all potentially blocking locks.
   let fresh=tx.query_one_raw(stmt("SELECT grant_id FROM pharos_node_hitl.grants WHERE tenant=$1 AND grant_id=$2 AND revision=$3 AND enabled AND can_answer AND server_durable AND expires_at>clock_timestamp()",vec![c.tenant.clone().into(),c.grant_id.clone().into(),c.grant_revision.into()])).await.map_err(|_|HitlError::Unavailable)?;
   if fresh.is_none(){return Err(HitlError::Denied)}
   if current.command.tenant!=c.tenant || current.command.node!=c.node || current.command.channel!=c.channel || current.command.session_ref!=c.session_ref || current.command.grant_id!=c.grant_id || current.command.grant_revision!=c.grant_revision || current.command.human!=c.human || current.command.human_membership!=c.human_membership || current.command.kind!=c.kind || current.command.interaction!=c.interaction || current.command.revision!=c.revision || current.command.fingerprint!=c.fingerprint || current.command.operation!=c.operation || current.command.expires_at!=c.expires_at {return Err(HitlError::Conflict)}
   if epoch.is_some_and(|value|value!=current.epoch) {return Err(HitlError::Conflict)}
   let locked=locked_transitions::LockedCommand::from_locked_rows(current.command.tenant.clone(),current.command.node.clone(),current.command.operation.clone(),current.epoch,current.state);
   match action {
    Action::Claim=>{let (next,until)=locked_transitions::claim(&tx,&locked).await?;Ok(Output::Lease(HitlLease{command:current.command,epoch:next,expires_at:until}))},
    Action::Start=>{locked_transitions::start(&tx,&locked).await?;Ok(Output::Done)},
    Action::Receipt(value)=>{locked_transitions::receipt(&tx,&locked,value).await?;Ok(Output::Done)},
    Action::Status=>Ok(Output::Status(HitlStatus{state:current.state,epoch:current.epoch})),
   }
  }).await.unwrap_or(Err(HitlError::Unavailable));
        match result {
            Ok(output) => {
                tokio::time::timeout(Duration::from_secs(15), tx.commit())
                    .await
                    .map_err(|_| HitlError::UnknownCommit)?
                    .map_err(|_| HitlError::UnknownCommit)?;
                Ok(output)
            }
            Err(error) => {
                tokio::time::timeout(Duration::from_secs(15), tx.rollback())
                    .await
                    .map_err(|_| HitlError::Unavailable)?
                    .map_err(|_| HitlError::Unavailable)?;
                Err(error)
            }
        }
    }
    pub async fn claim(&self, t: &TenantId, b: &str) -> Result<Option<HitlLease>, HitlError> {
        match self.operation(t, b, None, None, Action::Claim).await? {
            Output::Lease(v) => Ok(Some(v)),
            Output::None => Ok(None),
            _ => Err(HitlError::Unavailable),
        }
    }
    pub async fn start(&self, t: &TenantId, b: &str, o: &str, e: i64) -> Result<(), HitlError> {
        match self
            .operation(t, b, Some(o), Some(e), Action::Start)
            .await?
        {
            Output::Done => Ok(()),
            Output::None => Err(HitlError::Conflict),
            _ => Err(HitlError::Unavailable),
        }
    }
    pub async fn receipt(
        &self,
        t: &TenantId,
        b: &str,
        o: &str,
        e: i64,
        v: ReceiptStatus,
    ) -> Result<(), HitlError> {
        match self
            .operation(t, b, Some(o), Some(e), Action::Receipt(v))
            .await?
        {
            Output::Done => Ok(()),
            Output::None => Err(HitlError::Conflict),
            _ => Err(HitlError::Unavailable),
        }
    }
    pub async fn status(
        &self,
        t: &TenantId,
        b: &str,
        o: &str,
        e: i64,
    ) -> Result<Option<HitlStatus>, HitlError> {
        match self
            .operation(t, b, Some(o), Some(e), Action::Status)
            .await?
        {
            Output::Status(v) => Ok(Some(v)),
            Output::None => Ok(None),
            _ => Err(HitlError::Unavailable),
        }
    }
}
enum Action {
    Claim,
    Start,
    Receipt(ReceiptStatus),
    Status,
}
enum Output {
    None,
    Done,
    Lease(HitlLease),
    Status(HitlStatus),
}
