//! Cursor **ACP** wrapper (`agent acp`, JSON-RPC 2.0 over stdio).
//!
//! The shared engine lives in `pharos-adapter-acp`; this module only resolves
//! the Cursor executable, supplies Cursor identity, and injects Cursor's
//! right-panel surface extension plus its two vendor interaction methods. The
//! engine owns transport, correlation, prompts, timeouts and interaction
//! ownership, so there is exactly one ACP implementation in the workspace.
//!
//! Mapper/delivery is in `pharos-hitl::provider_questions`; this wrapper never
//! invents a reply the CLI did not ask for. The argv adapter remains the default
//! `cursor` choice and claims no HITL.

use crate::resolve::resolve_agent_executable;
use crate::surface_ingest::CursorSurfaceMapper;
use pharos_adapter_acp::{AcpIdentity, AcpSessionAdapter, AcpSurfaceExtension};
use pharos_agent_session::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome,
};
use pharos_api::{AdapterManifest, NativeQuestionRequest, SurfaceAdapterKind, SurfaceIngestItem};
use pharos_protocol::AdapterKind;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

/// Cursor's ACP session adapter: the shared engine plus Cursor surfaces.
pub struct CursorAcpSessionAdapter {
    inner: AcpSessionAdapter,
}

impl CursorAcpSessionAdapter {
    pub fn connect() -> Result<Self, AdapterError> {
        let executable = resolve_agent_executable().map_err(AdapterError::new)?;
        Self::connect_executable(&executable)
    }

    pub fn connect_executable(executable: &Path) -> Result<Self, AdapterError> {
        Self::connect_command(executable, vec!["acp".into()])
    }

    /// Connect a configured ACP v1 command without invoking a shell.
    pub fn connect_generic(executable: &Path, args: Vec<String>) -> Result<Self, AdapterError> {
        Ok(Self {
            inner: AcpSessionAdapter::connect_generic(executable, args)?,
        })
    }

    /// Reuse ACP transport while preserving the provider's public identity.
    pub fn connect_generic_for(
        executable: &Path,
        args: Vec<String>,
        kind: AdapterKind,
    ) -> Result<Self, AdapterError> {
        Ok(Self {
            inner: AcpSessionAdapter::connect_generic_for(executable, args, kind)?,
        })
    }

    fn connect_command(executable: &Path, args: Vec<String>) -> Result<Self, AdapterError> {
        Ok(Self {
            inner: AcpSessionAdapter::connect_command(
                executable,
                args,
                AcpIdentity::provider(AdapterKind::CursorAcp),
                Some(Box::new(CursorSurfaceExtension::default())),
            )?,
        })
    }

    pub fn executable(&self) -> &Path {
        self.inner.executable()
    }
}

impl SessionAdapter for CursorAcpSessionAdapter {
    fn input_config(&mut self, session_id: &str) -> Result<Option<pharos_protocol::session_config::SessionInputConfig>, AdapterError> {
        self.inner.input_config(session_id)
    }
    fn set_input_config(&mut self, session_id: &str, model: Option<&str>, effort: Option<&str>) -> Result<(), AdapterError> {
        self.inner.set_input_config(session_id, model, effort)
    }
    fn native_commands(&self, session_id: &str) -> Option<Vec<pharos_protocol::session_config::NativeSessionCommand>> {
        self.inner.native_commands(session_id)
    }
    fn kind(&self) -> AdapterKind {
        self.inner.kind()
    }
    fn is_disconnected(&mut self, session_id: &str) -> bool {
        self.inner.is_disconnected(session_id)
    }
    fn manifest(&self) -> AdapterManifest {
        self.inner.manifest()
    }
    fn start_session(&mut self, request: StartSessionRequest) -> Result<StartedSession, AdapterError> {
        self.inner.start_session(request)
    }
    fn supports_resume(&self) -> bool {
        self.inner.supports_resume()
    }
    fn resume_session(
        &mut self,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        self.inner.resume_session(request, vendor_session_id)
    }
    fn send_prompt(&mut self, session_id: &str, prompt: &str, mode: PromptMode) -> Result<StartedTurn, AdapterError> {
        self.inner.send_prompt(session_id, prompt, mode)
    }
    fn send_native_command(&mut self, session_id: &str, prompt: &str, mode: PromptMode) -> Result<StartedTurn, AdapterError> {
        self.inner.send_native_command(session_id, prompt, mode)
    }
    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        self.inner.interrupt(session_id)
    }
    fn active_turn_id(&self, session_id: &str) -> Option<String> {
        self.inner.active_turn_id(session_id)
    }
    fn supports_correlated_interrupt(&self, session_id: &str) -> bool {
        self.inner.supports_correlated_interrupt(session_id)
    }
    fn wait_turn(&mut self, session_id: &str, turn_id: &str, timeout: Duration) -> Result<TurnOutcome, AdapterError> {
        self.inner.wait_turn(session_id, turn_id, timeout)
    }
    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        self.inner.read_turns(session_id)
    }
    fn peek_turn(&mut self, session_id: &str) -> Option<TurnOutcome> {
        self.inner.peek_turn(session_id)
    }
    fn take_surface_ingest(&mut self) -> Vec<SurfaceIngestItem> {
        self.inner.take_surface_ingest()
    }
    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        self.inner.take_native_questions()
    }
    fn take_withdrawn_native(&mut self) -> Vec<String> {
        self.inner.take_withdrawn_native()
    }
    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<(), AdapterError> {
        self.inner.respond_native_question(request, reply)
    }
    fn close(&mut self) {
        self.inner.close();
    }
}

impl Drop for CursorAcpSessionAdapter {
    fn drop(&mut self) {
        self.close();
    }
}

/// Cursor's right-panel surfaces and its two vendor interaction methods.
///
/// State stays here, keyed by vendor session id; the engine only forwards
/// frames it received and never claims these surfaces on its own.
#[derive(Default)]
pub(crate) struct CursorSurfaceExtension {
    mappers: HashMap<String, CursorSurfaceMapper>,
}

impl AcpSurfaceExtension for CursorSurfaceExtension {
    fn capabilities(&self) -> Vec<String> {
        pharos_api::surface_manifest_capabilities(SurfaceAdapterKind::CursorAcp)
    }

    fn recognizes_native_method(&self, method: &str) -> bool {
        let lower = method.to_ascii_lowercase();
        lower.contains("cursor/ask_question") || lower.contains("cursor/create_plan")
    }

    fn on_session_started(
        &mut self,
        session_id: &str,
        workspace: &str,
        result: &Value,
        mcp_servers: &Value,
    ) -> Vec<SurfaceIngestItem> {
        let mut mapper = CursorSurfaceMapper::new(session_id);
        let mut items = mapper.ingest_session_new(result, Some(workspace));
        items.extend(mapper.ingest_mcp_servers(mcp_servers));
        self.mappers.insert(session_id.to_owned(), mapper);
        items
    }

    fn on_turn_started(&mut self, session_id: &str) -> Vec<SurfaceIngestItem> {
        self.mappers
            .get_mut(session_id)
            .map(CursorSurfaceMapper::ingest_turn_started)
            .unwrap_or_default()
    }

    fn on_session_update(&mut self, session_id: &str, update: &Value) -> Vec<SurfaceIngestItem> {
        self.mappers
            .entry(session_id.to_owned())
            .or_insert_with(|| CursorSurfaceMapper::new(session_id))
            .ingest_update(update)
    }

    fn on_prompt_result(&mut self, session_id: &str, result: &Value) -> Vec<SurfaceIngestItem> {
        self.mappers
            .get_mut(session_id)
            .map(|mapper| mapper.ingest_prompt_result(result))
            .unwrap_or_default()
    }
}

/// Surface the three documented Cursor ACP HITL methods as native frames.
pub fn native_frame(message: &Value, session_id: &str) -> Option<NativeQuestionRequest> {
    pharos_adapter_acp::native_frame(
        message,
        session_id,
        Some(&CursorSurfaceExtension::default()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn acp_hitl_methods_are_surfaced_and_others_are_not() {
        let question = json!({
            "jsonrpc": "2.0", "id": 7, "method": "cursor/ask_question",
            "params": {"callId": "call-1", "questions": [{"question": "Q?", "options": [{"id": "a", "label": "A"}]}]}
        });
        let frame = native_frame(&question, "pharos-1").expect("question frame");
        assert_eq!(frame.native_id, json!(7));
        assert_eq!(frame.method, "cursor/ask_question");
        assert_eq!(frame.payload["callId"], "call-1");

        let plan = json!({"jsonrpc": "2.0", "id": 8, "method": "cursor/create_plan", "params": {"plan": "# Plan"}});
        assert!(native_frame(&plan, "s").is_some());
        let permission = json!({"jsonrpc": "2.0", "id": 9, "method": "session/request_permission", "params": {"toolName": "bash"}});
        assert!(native_frame(&permission, "s").is_some());
        let update = json!({"jsonrpc": "2.0", "method": "session/update", "params": {}});
        assert!(native_frame(&update, "s").is_none());
    }

    #[test]
    fn cursor_surface_extension_claims_only_cursor_surfaces() {
        let extension = CursorSurfaceExtension::default();
        let capabilities = extension.capabilities();
        assert_eq!(
            capabilities,
            pharos_api::surface_manifest_capabilities(SurfaceAdapterKind::CursorAcp)
        );
        assert!(!capabilities.is_empty(), "Cursor ACP must keep its surface sections");
    }

    #[test]
    fn cursor_session_start_emits_its_real_surface_items() {
        let mut extension = CursorSurfaceExtension::default();
        let items = extension.on_session_started(
            "s",
            "/work",
            &json!({"models": [{"modelId": "m", "name": "M"}], "modes": [{"id": "ask", "name": "Ask"}]}),
            &json!([]),
        );
        assert!(!items.is_empty(), "session/new must produce Cursor surface state");
        let status = extension.on_turn_started("s");
        assert!(!status.is_empty(), "a started turn must update Cursor status");
        let result = extension.on_prompt_result("s", &json!({"stopReason": "end_turn"}));
        assert!(!result.is_empty(), "a finished turn must update Cursor status");
    }

    #[test]
    fn missing_cursor_binary_is_an_explicit_error() {
        let error = match CursorAcpSessionAdapter::connect_executable(Path::new(
            "/nonexistent/pharos-cursor-agent",
        )) {
            Ok(_) => panic!("a missing binary must never produce a session"),
            Err(error) => error,
        };
        assert!(error.message.contains("not available"), "{}", error.message);
    }
}
