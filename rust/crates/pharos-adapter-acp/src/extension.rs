//! Optional vendor extension for the shared ACP session engine.
//!
//! The engine owns transport, JSON-RPC correlation, session bookkeeping,
//! prompts, interrupts and interaction ownership. A vendor that needs more than
//! standard ACP (Cursor's right-panel surfaces and its two vendor interaction
//! methods) supplies this small, static object instead of a second engine.
//!
//! Every hook is optional and must be additive: an engine constructed with
//! `None` advertises exactly the standard capabilities and produces no surface
//! items. Implementations must not perform routing, ownership or authorization;
//! those remain with the Node/core.

use pharos_api::SurfaceIngestItem;
use serde_json::Value;

/// Additive per-vendor hooks around the shared ACP engine.
///
/// Hooks are called by the engine while it already holds its own state, so an
/// implementation only translates frames it understands and must be honest
/// when it does not.
pub trait AcpSurfaceExtension: Send {
    /// Extra manifest capabilities (for example `surface:<section>`).
    fn capabilities(&self) -> Vec<String> {
        Vec::new()
    }

    /// Whether this vendor additionally asks one of its own interaction
    /// methods. Standard `session/request_permission` and `elicitation/create`
    /// are always recognized by the engine.
    fn recognizes_native_method(&self, _method: &str) -> bool {
        false
    }

    /// A session was created or loaded; translate its initial surface state.
    fn on_session_started(
        &mut self,
        _session_id: &str,
        _workspace: &str,
        _result: &Value,
        _mcp_servers: &Value,
    ) -> Vec<SurfaceIngestItem> {
        Vec::new()
    }

    /// A prompt turn started on an owned session.
    fn on_turn_started(&mut self, _session_id: &str) -> Vec<SurfaceIngestItem> {
        Vec::new()
    }

    /// One parsed `session/update` frame, in arrival order.
    fn on_session_update(&mut self, _session_id: &str, _update: &Value) -> Vec<SurfaceIngestItem> {
        Vec::new()
    }

    /// The provider's terminal prompt result for a turn.
    fn on_prompt_result(&mut self, _session_id: &str, _result: &Value) -> Vec<SurfaceIngestItem> {
        Vec::new()
    }
}
