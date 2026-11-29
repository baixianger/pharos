//! PostgreSQL node ledger, gated on a checked identity store.
pub(crate) mod catalog;
mod postgres;
pub(crate) mod schema;
pub use postgres::{PgNodeStore, PgNodeAuthority, PgCheckedNode, NodeCredentialError};
pub(crate) use postgres::PgNodeProof;
#[cfg(test)]
mod tests;
mod locked_node_witness;
pub(crate) use locked_node_witness::{LockedNodeWitness,NodeDiscovery,NodeFenceError};
