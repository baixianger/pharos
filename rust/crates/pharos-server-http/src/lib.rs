//! Tenant Server HTTP adapters. This crate does not mount Node or combined routes.
pub mod human_client;
pub mod bridges;
pub mod connection_hub;
pub mod ephemeral_runs;
pub mod openapi_docs;
pub mod server_identity;
#[cfg(test)]
mod skills_registry;
// The old in-memory context harness has synthetic actor tokens and cannot be
// mounted by a production Host. Production status uses the authenticated
// SuperAgent surface and the durable Coordinator.
#[cfg(test)]
mod superagent_context;
pub mod tenant_projects;

#[cfg(feature = "server-identity")]
pub mod nodes;
#[cfg(feature = "server-identity")]
pub mod node_stream;
#[cfg(feature = "server-identity")]
pub mod directory;

#[cfg(feature = "server-identity")]
pub mod collaboration;
#[cfg(feature = "server-identity")]
pub mod agents;
#[cfg(feature = "server-identity")]
pub mod integrations;

#[cfg(feature = "superagent-surface")]
pub mod superagent_surface;
#[cfg(feature = "server-identity")]
pub mod webhooks_manage;
#[cfg(feature = "server-identity")]
pub mod connections_manage;
#[cfg(feature = "server-identity")]
pub mod model_keys_manage;

#[cfg(feature = "server-identity")]
pub mod human_requests;
#[cfg(feature = "server-identity")]
pub mod product_feedback_evidence;

#[cfg(feature = "server-identity")]
pub mod feedback;

#[cfg(feature = "server-identity")]
pub mod channel_stream;
#[cfg(feature = "server-identity")]
pub mod files_memory;
#[cfg(feature = "server-identity")]
pub mod guest_channel;
#[cfg(feature = "server-identity")]
pub mod native_human;

#[cfg(feature = "superagent-surface")]
pub mod pg_superagent_owner;
#[cfg(feature = "superagent-surface")]
pub mod pg_superagent_settings;
#[cfg(feature = "superagent-surface")]
pub mod pg_superagent_direct;
#[cfg(feature = "superagent-surface")]
pub mod pg_superagent_list;
#[cfg(feature = "server-identity")]
pub mod pg_model_keys_manage;
#[cfg(feature = "server-identity")]
pub mod pg_worker_grants;
#[cfg(feature = "server-identity")]
pub mod pg_node_worker;
#[cfg(feature = "server-identity")]
pub mod pg_connections_manage;
#[cfg(feature = "server-identity")]
pub mod pg_webhooks_manage;

#[cfg(feature = "server-identity")]
pub mod tenant_projects_pg;

#[cfg(feature = "server-identity")]
pub mod pg_node_http;

#[cfg(feature = "server-identity")]
pub mod pg_human_worker;
#[cfg(feature = "server-identity")]
#[cfg(feature = "server-identity")]
pub mod pg_agents;
#[cfg(feature = "server-identity")]
pub mod pg_channel_members;
#[cfg(feature = "server-identity")]
pub mod pg_channel_stream;
#[cfg(feature = "server-identity")]
pub mod pg_human_requests;
#[cfg(feature = "superagent-surface")]
pub mod pg_coordinator_human;
