//! Multi-provider `SessionAdapter` router.
//!
//! Routes session operations to the exact provider adapter (`codex`, `dsh`,
//! `agy`, `cursor-acp`, `claude`, `opencode`) that owns a given `session_id`,
//! using in-memory ownership plus durable `LifecycleStore` metadata across
//! restarts. Never guesses a fallback provider.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use pharos_agent_session::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome,
};
use pharos_api::{AdapterKind, AdapterManifest, NativeQuestionRequest, SessionProgress};
use pharos_protocol::session_lifecycle::{LifecycleVerbCapability, SessionLifecycleCapabilities};
use pharos_session::LifecycleStore;

pub struct MultiProviderAdapter {
    adapters: HashMap<String, Box<dyn SessionAdapter>>,
    default_provider: String,
    session_owners: HashMap<String, String>,
    /// Public Pharos ID -> (configured instance key, native session ID).
    instance_sessions: HashMap<String, (String, String)>,
    lifecycle: Option<Arc<LifecycleStore>>,
}

impl MultiProviderAdapter {
    fn register_bound(&mut self, session_id: &str, adapter: Box<dyn SessionAdapter>, started: StartedSession) -> StartedSession {
        let key = format!("codex-bound:{}", uuid::Uuid::new_v4());
        self.instance_sessions.insert(session_id.to_owned(), (key.clone(), started.session_id));
        self.session_owners.insert(session_id.to_owned(), key.clone());
        self.adapters.insert(key, adapter);
        StartedSession { session_id: session_id.to_owned(), vendor_thread_id: started.vendor_thread_id }
    }
    pub fn new(
        adapters: HashMap<String, Box<dyn SessionAdapter>>,
        default_provider: impl Into<String>,
    ) -> Self {
        Self {
            adapters,
            default_provider: default_provider.into(),
            session_owners: HashMap::new(),
            instance_sessions: HashMap::new(),
            lifecycle: None,
        }
    }

    pub fn with_lifecycle_store(mut self, lifecycle: Arc<LifecycleStore>) -> Self {
        self.lifecycle = Some(lifecycle);
        self
    }

    pub fn registered_providers(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.adapters.keys().cloned().collect();
        keys.sort();
        keys
    }

    fn resolve_provider(&self, session_or_vendor_id: &str) -> Result<String, AdapterError> {
        if let Some(owner) = self.session_owners.get(session_or_vendor_id) {
            return Ok(owner.clone());
        }
        if let Some(lifecycle) = self.lifecycle.as_ref() {
            let storage_error = |error: pharos_session::SessionError| {
                AdapterError::new(error.to_string()).with_code("storageFailed")
            };
            if let Some(meta) = lifecycle
                .get_session_metadata(session_or_vendor_id)
                .map_err(storage_error)?
            {
                let normalized = normalize_provider_key(&meta.agent_type);
                if self.adapters.contains_key(&normalized) {
                    return Ok(normalized);
                }
                return Err(AdapterError::new(format!(
                    "provider {:?} for session {session_or_vendor_id} is not available on this host",
                    meta.agent_type
                ))
                .with_code("unsupportedOperation"));
            }
            {
                let matches = lifecycle
                    .list_session_metadata_by_native_id(session_or_vendor_id)
                    .map_err(storage_error)?;
                if matches.len() > 1 {
                    return Err(AdapterError::new(format!(
                        "native session id {session_or_vendor_id} is ambiguous across {} sessions",
                        matches.len()
                    ))
                    .with_code("ambiguousSessionId"));
                }
                if let Some(meta) = matches.into_iter().next() {
                    let normalized = normalize_provider_key(&meta.agent_type);
                    if self.adapters.contains_key(&normalized) {
                        return Ok(normalized);
                    }
                    return Err(AdapterError::new(format!(
                        "provider {:?} for session {session_or_vendor_id} is not available on this host",
                        meta.agent_type
                    ))
                    .with_code("unsupportedOperation"));
                }
            }
            let discovered = lifecycle
                .resolve_discovered_session(session_or_vendor_id)
                .map_err(|error| {
                    let code = if matches!(error, pharos_session::SessionError::InvalidRequest(_)) {
                        "ambiguousSessionId"
                    } else {
                        "storageFailed"
                    };
                    AdapterError::new(error.to_string()).with_code(code)
                })?;
            if let Some(record) = discovered {
                if record.is_read_only_history() {
                    return Err(AdapterError::new(
                        "discovered history is read-only and has no resume contract",
                    )
                    .with_code("unsupportedOperation"));
                }
                let provider = normalize_provider_key(&record.agent);
                if self.adapters.contains_key(&provider) {
                    return Ok(provider);
                }
                return Err(AdapterError::new(format!(
                    "provider {:?} for discovered session is unavailable on this host",
                    record.agent
                ))
                .with_code("unsupportedOperation"));
            }
        }
        Err(AdapterError::new(format!(
            "no provider owner found for session {session_or_vendor_id}"
        )))
    }

    fn adapter_for_session_mut(
        &mut self,
        session_id: &str,
    ) -> Result<&mut Box<dyn SessionAdapter>, AdapterError> {
        let provider = self.resolve_provider(session_id)?;
        self.adapters.get_mut(&provider).ok_or_else(|| {
            AdapterError::new(format!("provider {provider} is unavailable"))
                .with_code("unsupportedOperation")
        })
    }

    fn native_for(&self, session_id: &str) -> String {
        self.instance_sessions
            .get(session_id)
            .map(|(_, native)| native.clone())
            .unwrap_or_else(|| session_id.to_owned())
    }

    fn public_for(&self, provider: &str, native: &str) -> Option<String> {
        self.instance_sessions
            .iter()
            .find(|(_, (owner, id))| owner == provider && id == native)
            .map(|(public, _)| public.clone())
    }
}

fn normalize_provider_key(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "antigravity" => "agy".to_string(),
        "gemini" | "gemini-cli" => "gemini-cli".to_string(),
        "claude-code" => "claude".to_string(),
        "cursor_acp" => "cursor-acp".to_string(),
        "cursor-cli" | "cursor-argv" => "cursor".to_string(),
        other => other.to_string(),
    }
}

fn merge_verb_capability<F>(
    adapters: &HashMap<String, Box<dyn SessionAdapter>>,
    pick: F,
) -> LifecycleVerbCapability
where
    F: Fn(&SessionLifecycleCapabilities) -> &LifecycleVerbCapability,
{
    let mut supported = false;
    let mut requires_confirmation = false;
    let mut stops_running_work = false;
    let mut permanent = false;
    for adapter in adapters.values() {
        let caps = adapter.lifecycle_capabilities();
        let v = pick(&caps);
        if v.supported {
            supported = true;
            requires_confirmation |= v.requires_confirmation;
            stops_running_work |= v.stops_running_work;
            permanent |= v.permanent;
        }
    }
    LifecycleVerbCapability {
        supported,
        requires_confirmation,
        stops_running_work,
        permanent,
    }
}

impl SessionAdapter for MultiProviderAdapter {
    fn supports_source_bound(&self) -> bool { self.adapters.contains_key("codex") }
    fn resume_source_bound_for(
        &mut self, session_id: &str, request: StartSessionRequest, native_id: &str,
        home: &std::path::Path, source: &std::path::Path, cwd: &std::path::Path,
    ) -> Result<StartedSession, AdapterError> {
        if let Some(key) = self.session_owners.get(session_id).cloned() {
            let local = self.instance_sessions.get(session_id).filter(|(owner, _)| owner == &key)
                .map(|(_, local)| local.clone()).ok_or_else(|| AdapterError::new("bound session ownership unavailable"))?;
            if !key.starts_with("codex-bound:") { return Err(AdapterError::new("session is already owned by another adapter")); }
            let adapter = self.adapters.get_mut(&key).ok_or_else(|| AdapterError::new("bound adapter unavailable"))?;
            if adapter.native_session_id(&local).as_deref() != Some(native_id) || adapter.is_disconnected(&local) {
                return Err(AdapterError::new("bound session ownership cannot be verified"));
            }
            return Ok(StartedSession {session_id:session_id.to_owned(),vendor_thread_id:native_id.to_owned()});
        }
        if !self.adapters.contains_key("codex") {
            return Err(AdapterError::new("Codex session is unavailable or already owned").with_code("unsupportedOperation"));
        }
        let mut adapter = pharos_codex_adapter::CodexSessionAdapter::connect_stdio_existing_home(home)?;
        let started = adapter.resume_source_bound(request, native_id, home, source, cwd)?;
        Ok(self.register_bound(session_id, Box::new(adapter), started))
    }
    fn native_commands(&self, session_id: &str) -> Option<Vec<pharos_protocol::session_config::NativeSessionCommand>> {
        let provider = self.resolve_provider(session_id).ok()?;
        let native = self.native_for(session_id);
        self.adapters.get(&provider)?.native_commands(&native)
    }
    fn input_config(
        &mut self,
        session_id: &str,
    ) -> Result<Option<pharos_protocol::session_config::SessionInputConfig>, AdapterError> {
        let native = self.native_for(session_id);
        self.adapter_for_session_mut(session_id)?
            .input_config(&native)
    }
    fn set_input_config(
        &mut self,
        session_id: &str,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<(), AdapterError> {
        let native = self.native_for(session_id);
        self.adapter_for_session_mut(session_id)?
            .set_input_config(&native, model, effort)
    }
    fn is_disconnected(&mut self, session_id: &str) -> bool {
        let native = self.native_for(session_id);
        self.adapter_for_session_mut(session_id)
            .map(|adapter| adapter.is_disconnected(&native))
            .unwrap_or(false)
    }
    fn kind(&self) -> AdapterKind {
        self.adapters
            .get(&self.default_provider)
            .map(|a| a.kind())
            .unwrap_or(AdapterKind::Codex)
    }

    fn manifest(&self) -> AdapterManifest {
        self.adapters
            .get(&self.default_provider)
            .map(|a| a.manifest())
            .unwrap_or(AdapterManifest {
                id: "multi-provider".into(),
                kind: AdapterKind::Codex,
                capabilities: Default::default(),
            })
    }

    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        let target_provider = normalize_provider_key(&self.default_provider);
        if target_provider.starts_with("acp:") {
            return Err(
                AdapterError::new("select an explicit ACP providerInstanceId")
                    .with_code("unsupportedOperation"),
            );
        }
        let adapter = self.adapters.get_mut(&target_provider).ok_or_else(|| {
            AdapterError::new(format!("provider {target_provider} is not configured"))
                .with_code("unsupportedOperation")
        })?;
        let started = adapter.start_session(request)?;
        self.session_owners
            .insert(started.session_id.clone(), target_provider);
        Ok(started)
    }

    fn start_session_for_provider(
        &mut self,
        provider: AdapterKind,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        let target_provider = normalize_provider_key(provider.as_str());
        let adapter = self.adapters.get_mut(&target_provider).ok_or_else(|| {
            AdapterError::new(format!(
                "provider `{}` is not configured on this server",
                provider.as_str()
            ))
            .with_code("unsupportedOperation")
        })?;
        let started = adapter.start_session(request)?;
        self.session_owners
            .insert(started.session_id.clone(), target_provider);
        Ok(started)
    }

    fn start_session_for_instance(
        &mut self,
        instance: &str,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        self.start_session_for_provider_instance(AdapterKind::Acp, instance, request)
    }

    fn start_session_for_provider_instance(
        &mut self,
        provider: AdapterKind,
        instance: &str,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        if !matches!(provider, AdapterKind::Acp | AdapterKind::OpenCode) {
            return Err(
                AdapterError::new("provider does not support named instances")
                    .with_code("unsupportedOperation"),
            );
        }
        let key = format!("{}:{instance}", provider.as_str());
        let adapter = self.adapters.get_mut(&key).ok_or_else(|| {
            AdapterError::new(format!("provider instance {key:?} is not configured"))
                .with_code("unsupportedOperation")
        })?;
        let started = adapter.start_session(request)?;
        let public = format!("{}-{}", provider.as_str(), uuid::Uuid::new_v4());
        self.instance_sessions
            .insert(public.clone(), (key.clone(), started.session_id));
        self.session_owners.insert(public.clone(), key);
        Ok(StartedSession {
            session_id: public,
            vendor_thread_id: started.vendor_thread_id,
        })
    }

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        let native = self.native_for(session_id);
        let mut turn = self
            .adapter_for_session_mut(session_id)?
            .send_prompt(&native, prompt, mode)?;
        turn.session_id = session_id.to_owned();
        Ok(turn)
    }

    fn send_native_command(&mut self, session_id: &str, prompt: &str, mode: PromptMode) -> Result<StartedTurn, AdapterError> {
        let native = self.native_for(session_id);
        let mut turn = self.adapter_for_session_mut(session_id)?.send_native_command(&native, prompt, mode)?;
        turn.session_id = session_id.to_owned();
        Ok(turn)
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        let native = self.native_for(session_id);
        let mut result = self
            .adapter_for_session_mut(session_id)?
            .interrupt(&native)?;
        result.session_id = session_id.to_owned();
        Ok(result)
    }

    fn active_turn_id(&self, session_id: &str) -> Option<String> {
        // A live session owner was established by start/resume. Do not infer an
        // interrupt target from a display name or ambiguous historical metadata.
        let owner = self.session_owners.get(session_id)?;
        let native = self.native_for(session_id);
        self.adapters.get(owner)?.active_turn_id(&native)
    }
    fn supports_correlated_interrupt(&self, session_id: &str) -> bool {
        let Some(owner) = self.session_owners.get(session_id) else {
            return false;
        };
        self.adapters.get(owner).is_some_and(|adapter| {
            adapter.supports_correlated_interrupt(&self.native_for(session_id))
        })
    }

    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<TurnOutcome, AdapterError> {
        let native = self.native_for(session_id);
        self.adapter_for_session_mut(session_id)?
            .wait_turn(&native, turn_id, timeout)
    }

    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        let native = self.native_for(session_id);
        self.adapter_for_session_mut(session_id)?
            .read_turns(&native)
    }

    fn peek_turn(&mut self, session_id: &str) -> Option<TurnOutcome> {
        let provider = self.resolve_provider(session_id).ok()?;
        let native = self.native_for(session_id);
        self.adapters.get_mut(&provider)?.peek_turn(&native)
    }

    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        let mut out = Vec::new();
        let keys: Vec<_> = self.adapters.keys().cloned().collect();
        for key in keys {
            let frames = self
                .adapters
                .get_mut(&key)
                .map(|adapter| adapter.take_native_questions())
                .unwrap_or_default();
            for mut frame in frames {
                if frame
                    .payload
                    .get("_pharosServerScope")
                    .is_some_and(|scope| !scope.is_null())
                {
                    self.session_owners
                        .insert(frame.session_id.clone(), key.clone());
                    frame.payload["_pharosProviderKey"] = serde_json::json!(key);
                } else if let Some(public) = self.public_for(&key, &frame.session_id) {
                    frame.session_id = public;
                }
                out.push(frame);
            }
        }
        out
    }

    fn take_withdrawn_native(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for adapter in self.adapters.values_mut() {
            out.extend(adapter.take_withdrawn_native());
        }
        out
    }

    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<(), AdapterError> {
        let native = self.native_for(&request.session_id);
        let mut routed = request.clone();
        routed.session_id = native;
        self.adapter_for_session_mut(&request.session_id)?
            .respond_native_question(&routed, reply)
    }

    fn respond_native_question_delivery(
        &mut self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<pharos_agent_session::NativeReplyDelivery, AdapterError> {
        let native = self.native_for(&request.session_id);
        let mut routed = request.clone();
        routed.session_id = native;
        self.adapter_for_session_mut(&request.session_id)?
            .respond_native_question_delivery(&routed, reply)
    }

    fn take_progress_updates(&mut self) -> Vec<(String, SessionProgress)> {
        let mut out = Vec::new();
        for key in self.adapters.keys().cloned().collect::<Vec<_>>() {
            let updates = self.adapters.get_mut(&key).map(|a| a.take_progress_updates()).unwrap_or_default();
            for (id, progress) in updates {
                out.push((self.public_for(&key, &id).unwrap_or(id), progress));
            }
        }
        out
    }

    fn take_surface_ingest(&mut self) -> Vec<pharos_api::SurfaceIngestItem> {
        let mut out = Vec::new();
        for key in self.adapters.keys().cloned().collect::<Vec<_>>() {
            let items = self.adapters.get_mut(&key).map(|a| a.take_surface_ingest()).unwrap_or_default();
            for mut item in items {
                let id = match &mut item {
                    pharos_api::SurfaceIngestItem::Event(event) => &mut event.session_id,
                    pharos_api::SurfaceIngestItem::TerminalOutput { session_id, .. }
                    | pharos_api::SurfaceIngestItem::CommandOutput { session_id, .. }
                    | pharos_api::SurfaceIngestItem::Artifact { session_id, .. } => session_id,
                };
                if let Some(public) = self.public_for(&key, id) { *id = public; }
                out.push(item);
            }
        }
        out
    }

    fn supports_mode_update(&self) -> bool {
        self.adapters
            .values()
            .any(|adapter| adapter.supports_mode_update())
    }

    fn supports_mode_update_for_session(&self, session_id: &str) -> bool {
        self.resolve_provider(session_id)
            .ok()
            .and_then(|provider| self.adapters.get(&provider))
            .is_some_and(|adapter| adapter.supports_mode_update())
    }

    fn set_mode(&mut self, session_id: &str, mode: &str) -> Result<(), AdapterError> {
        let native = self.native_for(session_id);
        self.adapter_for_session_mut(session_id)?
            .set_mode(&native, mode)
    }

    fn lifecycle_capabilities(&self) -> SessionLifecycleCapabilities {
        SessionLifecycleCapabilities {
            archive: merge_verb_capability(&self.adapters, |c| &c.archive),
            restore: merge_verb_capability(&self.adapters, |c| &c.restore),
            delete: merge_verb_capability(&self.adapters, |c| &c.delete),
            list_archived: self
                .adapters
                .values()
                .any(|a| a.lifecycle_capabilities().list_archived),
        }
    }

    fn lifecycle_capabilities_for_session(&self, session_id: &str) -> SessionLifecycleCapabilities {
        self.resolve_provider(session_id)
            .ok()
            .and_then(|provider| self.adapters.get(&provider))
            .map(|adapter| adapter.lifecycle_capabilities())
            .unwrap_or_default()
    }

    fn supports_resume_for_session(&self, session_id: &str) -> bool {
        self.resolve_provider(session_id)
            .ok()
            .and_then(|provider| self.adapters.get(&provider))
            .is_some_and(|adapter| adapter.supports_resume())
    }

    fn set_archived(
        &mut self,
        session_id: &str,
        archived: bool,
        stop_activity: bool,
    ) -> Result<(), AdapterError> {
        let native = self.native_for(session_id);
        self.adapter_for_session_mut(session_id)?
            .set_archived(&native, archived, stop_activity)
    }

    fn supports_resume(&self) -> bool {
        self.adapters.values().any(|a| a.supports_resume())
    }

    fn resume_session(
        &mut self,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        let provider = self.resolve_provider(vendor_session_id)?;
        if provider.starts_with("codex-bound:") { return Err(AdapterError::new("source-bound session requires explicit source verification").with_code("unsupportedOperation")); }
        let adapter = self.adapters.get_mut(&provider).ok_or_else(|| {
            AdapterError::new(format!("provider {provider} is unavailable"))
                .with_code("unsupportedOperation")
        })?;
        let started = adapter.resume_session(request, vendor_session_id)?;
        self.session_owners
            .insert(started.session_id.clone(), provider);
        Ok(started)
    }

    fn resume_session_for(
        &mut self,
        session_id: &str,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        let provider = self.resolve_provider(session_id)?;
        if provider.starts_with("codex-bound:") { return Err(AdapterError::new("source-bound session requires explicit source verification").with_code("unsupportedOperation")); }
        let started = self
            .adapters
            .get_mut(&provider)
            .ok_or_else(|| AdapterError::new("provider instance unavailable"))?
            .resume_session(request, vendor_session_id)?;
        if provider.starts_with("acp:") || provider.starts_with("opencode:") {
            self.instance_sessions.insert(
                session_id.to_owned(),
                (provider.clone(), started.session_id),
            );
            self.session_owners.insert(session_id.to_owned(), provider);
            Ok(StartedSession {
                session_id: session_id.to_owned(),
                vendor_thread_id: started.vendor_thread_id,
            })
        } else {
            self.session_owners
                .insert(started.session_id.clone(), provider);
            Ok(started)
        }
    }

    fn native_session_id(&self, session_id: &str) -> Option<String> {
        if let Some((owner, adapter_session_id)) = self.instance_sessions.get(session_id) {
            return self.adapters.get(owner).and_then(|a| a.native_session_id(adapter_session_id))
                .or_else(|| Some(adapter_session_id.clone()));
        }
        let provider = self.resolve_provider(session_id).ok()?;
        self.adapters.get(&provider)?.native_session_id(session_id)
    }

    fn delete_session(
        &mut self,
        session_id: &str,
        confirm_session_id: &str,
    ) -> Result<bool, AdapterError> {
        let native = self.native_for(session_id);
        let confirmation = if confirm_session_id == session_id { native.as_str() } else { confirm_session_id };
        self.adapter_for_session_mut(session_id)?
            .delete_session(&native, confirmation)
    }

    fn close(&mut self) {
        for adapter in self.adapters.values_mut() {
            adapter.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_agent_session::TurnStatus;
    use pharos_session::SessionMetadataRecord;

    struct StubAdapter {
        kind: AdapterKind,
        label: &'static str,
    }

    impl SessionAdapter for StubAdapter {
        fn kind(&self) -> AdapterKind {
            self.kind
        }
        fn manifest(&self) -> AdapterManifest {
            AdapterManifest {
                id: self.label.into(),
                kind: self.kind,
                capabilities: Default::default(),
            }
        }
        fn start_session(
            &mut self,
            _request: StartSessionRequest,
        ) -> Result<StartedSession, AdapterError> {
            Ok(StartedSession {
                session_id: format!("sess-{}", self.label),
                vendor_thread_id: format!("vendor-{}", self.label),
            })
        }
        fn send_prompt(
            &mut self,
            session_id: &str,
            _prompt: &str,
            _mode: PromptMode,
        ) -> Result<StartedTurn, AdapterError> {
            Ok(StartedTurn {
                session_id: session_id.to_string(),
                turn_id: format!("turn-{}", self.label),
            })
        }
        fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
            Ok(InterruptOutcome {
                session_id: session_id.to_string(),
                turn_id: None,
                turn_status: Some(TurnStatus::Interrupted),
            })
        }
        fn active_turn_id(&self, session_id: &str) -> Option<String> {
            (self.label == "dsh" && session_id == "native-dsh").then(|| "dsh-turn".into())
        }
        fn supports_correlated_interrupt(&self, _session_id: &str) -> bool {
            self.label == "dsh"
        }
        fn wait_turn(
            &mut self,
            _session_id: &str,
            turn_id: &str,
            _timeout: Duration,
        ) -> Result<TurnOutcome, AdapterError> {
            Ok(TurnOutcome {
                turn_id: turn_id.to_string(),
                status: TurnStatus::Completed,
                raw_status: "completed".into(),
                vendor_error: None,
                assistant_text: self.label.to_string(),
                parts: Vec::new(),
            })
        }
        fn read_turns(&mut self, _session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
            Ok(Vec::new())
        }
        fn take_progress_updates(&mut self) -> Vec<(String, SessionProgress)> {
            if self.label == "bound" { vec![("bound-local".into(), SessionProgress {goal:None,todos:vec![]})] } else { vec![] }
        }
        fn take_surface_ingest(&mut self) -> Vec<pharos_api::SurfaceIngestItem> {
            if self.label == "bound" { vec![pharos_api::SurfaceIngestItem::TerminalOutput {session_id:"bound-local".into(),stream_id:"stream".into(),chunk:vec![]}] } else { vec![] }
        }
        fn supports_resume(&self) -> bool {
            true
        }
        fn native_session_id(&self, session_id: &str) -> Option<String> {
            (self.label == "bound" && session_id == "bound-local").then(|| "native".into())
        }
        fn resume_session(
            &mut self,
            _request: StartSessionRequest,
            vendor_session_id: &str,
        ) -> Result<StartedSession, AdapterError> {
            Ok(StartedSession {
                session_id: format!("resumed-{}", self.label),
                vendor_thread_id: vendor_session_id.to_string(),
            })
        }
        fn close(&mut self) {}
    }

    #[test]
    fn bound_session_uses_its_own_adapter_for_send_and_control() {
        let adapters: HashMap<String, Box<dyn SessionAdapter>> = HashMap::from([
            ("codex".into(), Box::new(StubAdapter {kind:AdapterKind::Codex,label:"shared"}) as Box<dyn SessionAdapter>),
        ]);
        let mut router = MultiProviderAdapter::new(adapters, "codex");
        router.register_bound("public", Box::new(StubAdapter {kind:AdapterKind::Codex,label:"bound"}), StartedSession {session_id:"bound-local".into(),vendor_thread_id:"native".into()});
        let turn = router.send_prompt("public", "fixture", PromptMode::Queue).unwrap();
        assert_eq!(turn.session_id, "public");
        assert_eq!(turn.turn_id, "turn-bound");
        assert_eq!(router.wait_turn("public", "t", Duration::ZERO).unwrap().assistant_text, "bound");
        assert_eq!(router.interrupt("public").unwrap().session_id, "public");
        assert!(router.read_turns("public").unwrap().is_empty());
        assert_eq!(router.native_session_id("public").as_deref(), Some("native"));
        assert_eq!(router.take_progress_updates()[0].0, "public");
        assert!(matches!(&router.take_surface_ingest()[0], pharos_api::SurfaceIngestItem::TerminalOutput {session_id, ..} if session_id == "public"));
        let reused = router.resume_source_bound_for("public", StartSessionRequest {workspace_path:"/fixture".into(),mode:None,model:None}, "native", std::path::Path::new("/home"), std::path::Path::new("/source"), std::path::Path::new("/fixture")).unwrap();
        assert_eq!(reused.session_id, "public");
        assert_eq!(router.send_prompt("public", "fixture", PromptMode::Queue).unwrap().turn_id, "turn-bound");
        assert!(router.resume_source_bound_for("public", StartSessionRequest {workspace_path:"/fixture".into(),mode:None,model:None}, "other", std::path::Path::new("/home"), std::path::Path::new("/source"), std::path::Path::new("/fixture")).is_err());
        let generic = StartSessionRequest {workspace_path:"/fixture".into(),mode:None,model:None};
        assert!(router.resume_session_for("public", generic, "native").is_err());
    }

    #[test]
    fn interrupt_capability_uses_live_owner_and_exact_instance_mapping() {
        let adapters: HashMap<String, Box<dyn SessionAdapter>> = HashMap::from([
            (
                "dsh".into(),
                Box::new(StubAdapter {
                    kind: AdapterKind::Dsh,
                    label: "dsh",
                }) as Box<dyn SessionAdapter>,
            ),
            (
                "other".into(),
                Box::new(StubAdapter {
                    kind: AdapterKind::Codex,
                    label: "other",
                }) as Box<dyn SessionAdapter>,
            ),
        ]);
        let mut router = MultiProviderAdapter::new(adapters, "other");
        router.session_owners.insert("public".into(), "dsh".into());
        router
            .instance_sessions
            .insert("public".into(), ("dsh".into(), "native-dsh".into()));
        router.session_owners.insert("wrong".into(), "other".into());
        assert_eq!(router.active_turn_id("public").as_deref(), Some("dsh-turn"));
        assert!(router.supports_correlated_interrupt("public"));
        assert!(!router.supports_correlated_interrupt("wrong"));
        assert_eq!(router.active_turn_id("wrong"), None);
        assert_eq!(router.active_turn_id("native-dsh"), None);
    }

    fn historical_record(
        agent: &str,
        native: &str,
        read_only: bool,
    ) -> pharos_session::DiscoveredSessionRecord {
        pharos_session::DiscoveredSessionRecord {
            agent: agent.into(),
            machine_id: "owner".into(),
            native_id: native.into(),
            cwd: "/repo".into(),
            title: "History".into(),
            model: None,
            updated_at: "2026-11-21T00:00:00Z".into(),
            source_path: "/history".into(),
            size: 1,
            mtime: 1,
            parse_offset: 1,
            tokens_used: 0,
            resume_command: (!read_only).then(|| format!("{agent} resume {native}")),
            resume_command_known: true,
        }
    }

    fn historical_router(store: Arc<LifecycleStore>) -> MultiProviderAdapter {
        let mut entries: HashMap<String, Box<dyn SessionAdapter>> = HashMap::new();
        entries.insert(
            "codex".into(),
            Box::new(StubAdapter {
                kind: AdapterKind::Codex,
                label: "codex-history",
            }),
        );
        entries.insert(
            "dsh".into(),
            Box::new(StubAdapter {
                kind: AdapterKind::Dsh,
                label: "wrong-default",
            }),
        );
        MultiProviderAdapter::new(entries, "dsh").with_lifecycle_store(store)
    }

    fn historical_request() -> StartSessionRequest {
        StartSessionRequest {
            workspace_path: "/repo".into(),
            model: None,
            mode: None,
        }
    }

    #[test]
    fn historical_resume_routes_to_discovered_owner_not_default_provider() {
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        store
            .upsert_discovered_session(&historical_record("codex", "native-history", false))
            .unwrap();
        let mut router = historical_router(store);
        let id = "discovered:codex:owner:native-history";
        assert!(router.supports_resume_for_session(id));
        let resumed = router
            .resume_session_for(id, historical_request(), "native-history")
            .unwrap();
        assert_eq!(resumed.session_id, "resumed-codex-history");
        assert_eq!(resumed.vendor_thread_id, "native-history");
    }

    #[test]
    fn historical_resume_unavailable_provider_is_explicitly_unsupported() {
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        store
            .upsert_discovered_session(&historical_record("claude", "native-history", false))
            .unwrap();
        let mut router = historical_router(store);
        let error = router
            .resume_session_for(
                "discovered:claude:owner:native-history",
                historical_request(),
                "native-history",
            )
            .unwrap_err();
        assert_eq!(error.code, Some("unsupportedOperation"));
    }

    #[test]
    fn historical_resume_rejects_ambiguous_native_alias_but_accepts_exact_owner() {
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        for agent in ["codex", "dsh"] {
            store
                .upsert_discovered_session(&historical_record(agent, "shared-history", false))
                .unwrap();
        }
        let mut router = historical_router(store);
        let error = router
            .resume_session_for("shared-history", historical_request(), "shared-history")
            .unwrap_err();
        assert_eq!(error.code, Some("ambiguousSessionId"));
        let resumed = router
            .resume_session_for(
                "discovered:codex:owner:shared-history",
                historical_request(),
                "shared-history",
            )
            .unwrap();
        assert_eq!(resumed.session_id, "resumed-codex-history");
    }

    #[test]
    fn historical_resume_read_only_record_does_not_advertise_or_start_control() {
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        store
            .upsert_discovered_session(&historical_record("codex", "editor-history", true))
            .unwrap();
        let mut router = historical_router(store);
        let id = "discovered:codex:owner:editor-history";
        assert!(!router.supports_resume_for_session(id));
        let error = router
            .resume_session_for(id, historical_request(), "editor-history")
            .unwrap_err();
        assert_eq!(error.code, Some("unsupportedOperation"));
    }

    #[test]
    fn historical_resume_store_error_does_not_guess_from_discovered_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lifecycle.db");
        let store = Arc::new(LifecycleStore::open_path(&path).unwrap());
        store
            .upsert_discovered_session(&historical_record("codex", "native-history", false))
            .unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TABLE session_metadata")
            .unwrap();
        let mut router = historical_router(store);
        let error = router
            .resume_session_for(
                "discovered:codex:owner:native-history",
                historical_request(),
                "native-history",
            )
            .unwrap_err();
        assert_eq!(error.code, Some("storageFailed"));
    }

    #[tokio::test]
    async fn historical_resume_config_is_read_only_and_matches_the_configured_provider() {
        use axum::{
            body::Body,
            http::{Request, StatusCode},
        };
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        for backend in ["auto", "codex", "none"] {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
            for record in [
                historical_record("codex", "history", false),
                historical_record("dsh", "dsh-history", false),
                historical_record("codex", "readonly", true),
                historical_record("claude", "unavailable", false),
                historical_record("codex", "ambiguous", false),
                historical_record("dsh", "ambiguous", false),
            ] {
                store.upsert_discovered_session(&record).unwrap();
            }
            let events = crate::EventBus::new(16);
            let goals = pharos_goals::open_goals_db(dir.path()).unwrap();
            let service = match backend {
                "auto" => crate::RealSessionService::with_live_adapter_on_host(
                    "owner",
                    Box::new(historical_router(store.clone())),
                    goals,
                    events.clone(),
                    "auto",
                ),
                "codex" => crate::RealSessionService::with_live_adapter_on_host(
                    "owner",
                    Box::new(StubAdapter {
                        kind: AdapterKind::Codex,
                        label: "single-codex",
                    }),
                    goals,
                    events.clone(),
                    "codex",
                ),
                _ => crate::RealSessionService::unconfigured(goals, events.clone()),
            }
            .with_lifecycle_store(store.clone());
            let app = crate::api_router(crate::AppState::new(
                Arc::new(crate::SqliteChatStore::open_in_memory().unwrap()),
                Arc::new(service),
                events,
            ));
            for (agent, native, expected) in [
                ("codex", "history", backend != "none"),
                ("dsh", "dsh-history", backend == "auto"),
                ("codex", "readonly", false),
                ("claude", "unavailable", false),
            ] {
                let id = format!("discovered:{agent}:owner:{native}");
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri(format!("/api/v1/sessions/{id}/config"))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK, "{backend}/{native}");
                let value: serde_json::Value = serde_json::from_slice(
                    &response.into_body().collect().await.unwrap().to_bytes(),
                )
                .unwrap();
                assert_eq!(value["sessionId"], id);
                assert_eq!(value["supported"], false);
                assert_eq!(value["readonly"], true);
                assert_eq!(value["supportedFields"], serde_json::json!([]));
                assert_eq!(
                    value["capabilities"]["revive"], expected,
                    "{backend}/{native}"
                );
                assert_eq!(value["capabilities"]["stop"], false);
                assert!(value.get("mode").is_none());
                assert!(value.get("model").is_none());
            }
            for (id, status) in [
                ("ambiguous", StatusCode::BAD_REQUEST),
                ("missing", StatusCode::NOT_FOUND),
            ] {
                assert_eq!(
                    app.clone()
                        .oneshot(
                            Request::builder()
                                .uri(format!("/api/v1/sessions/{id}/config"))
                                .body(Body::empty())
                                .unwrap()
                        )
                        .await
                        .unwrap()
                        .status(),
                    status
                );
            }
            assert!(
                store.list_session_metadata().unwrap().is_empty(),
                "read-only query must not attach or resume"
            );
        }
    }

    #[tokio::test]
    async fn historical_resume_native_history_is_explicitly_unsupported_without_promotion() {
        use axum::{
            body::Body,
            http::{Request, StatusCode},
        };
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        for live in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
            for record in [
                historical_record("codex", "history", false),
                historical_record("cursor", "readonly", true),
                historical_record("claude", "unavailable", false),
                historical_record("codex", "ambiguous", false),
                historical_record("dsh", "ambiguous", false),
            ] {
                store.upsert_discovered_session(&record).unwrap();
            }
            let events = crate::EventBus::new(16);
            let goals = pharos_goals::open_goals_db(dir.path()).unwrap();
            let service = if live {
                crate::RealSessionService::with_live_adapter_on_host(
                    "owner",
                    Box::new(historical_router(store.clone())),
                    goals,
                    events.clone(),
                    "auto",
                )
            } else {
                crate::RealSessionService::unconfigured(goals, events.clone())
            }
            .with_lifecycle_store(store.clone());
            let app = crate::api_router(crate::AppState::new(
                Arc::new(crate::SqliteChatStore::open_in_memory().unwrap()),
                Arc::new(service),
                events,
            ));
            for id in [
                "discovered:codex:owner:history",
                "discovered:cursor:owner:readonly",
                "discovered:claude:owner:unavailable",
            ] {
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri(format!("/api/v1/sessions/{id}/history"))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    response.status(),
                    StatusCode::BAD_GATEWAY,
                    "live={live}/{id}"
                );
                let value: serde_json::Value = serde_json::from_slice(
                    &response.into_body().collect().await.unwrap().to_bytes(),
                )
                .unwrap();
                assert_eq!(value["error"]["code"], "unsupportedOperation");
                assert!(
                    value["error"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("native history")
                );
            }
            for (id, status) in [
                ("ambiguous", StatusCode::BAD_REQUEST),
                ("missing", StatusCode::NOT_FOUND),
            ] {
                assert_eq!(
                    app.clone()
                        .oneshot(
                            Request::builder()
                                .uri(format!("/api/v1/sessions/{id}/history"))
                                .body(Body::empty())
                                .unwrap()
                        )
                        .await
                        .unwrap()
                        .status(),
                    status
                );
            }
            assert!(
                store.list_session_metadata().unwrap().is_empty(),
                "history query must not attach or resume"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn historical_resume_owner_bridge_accepts_only_owned_recovery_targets() {
        use pharos_mesh::{HostSessionFault, HostSessionHandler};
        use pharos_protocol::host_session::{HostSessionActionPayload, HostSessionActionRequest};
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        let mut foreign = historical_record("codex", "foreign", false);
        foreign.machine_id = "another-machine".into();
        for record in [
            historical_record("codex", "history", false),
            historical_record("codex", "readonly", true),
            historical_record("claude", "unavailable", false),
            historical_record("codex", "ambiguous", false),
            historical_record("dsh", "ambiguous", false),
            foreign,
        ] {
            store.upsert_discovered_session(&record).unwrap();
        }
        let events = crate::EventBus::new(16);
        let service = crate::RealSessionService::with_live_adapter_on_host(
            "owner",
            Box::new(historical_router(store.clone())),
            pharos_goals::open_goals_db(dir.path()).unwrap(),
            events.clone(),
            "auto",
        )
        .with_lifecycle_store(store.clone());
        let state = crate::AppState::new(
            Arc::new(crate::SqliteChatStore::open_in_memory().unwrap()),
            Arc::new(service),
            events,
        );
        let mut owner = state.hosts.get_host("local").unwrap();
        owner.host_id = "owner".into();
        let handler = Arc::new(crate::session_mesh::SessionOwnerHandler::new(
            owner,
            state.sessions,
            store.clone(),
        ));
        let invoke = |owner: &str, id: &str, action: HostSessionActionPayload| {
            let handler = handler.clone();
            let request = HostSessionActionRequest::new(
                "history-owned-action",
                owner,
                id,
                format!("key-{owner}-{id}"),
                action,
            );
            tokio::task::spawn_blocking(move || handler.action(request))
        };
        for (id, expected) in [
            ("discovered:codex:owner:history", true),
            ("discovered:codex:owner:readonly", false),
        ] {
            let query_handler = handler.clone();
            let query =
                pharos_protocol::host_session::HostSessionQueryRequest::session_config("owner", id);
            let result = tokio::task::spawn_blocking(move || query_handler.query(query))
                .await
                .unwrap()
                .unwrap();
            let pharos_protocol::host_session::HostSessionQueryData::Config { config } =
                result.data
            else {
                panic!("wrong config response")
            };
            assert_eq!(config.session_id, id);
            assert_eq!(config.capabilities.revive, expected);
            assert!(config.readonly);
        }
        for id in [
            "discovered:codex:owner:history",
            "discovered:codex:owner:readonly",
        ] {
            let query_handler = handler.clone();
            let query = pharos_protocol::host_session::HostSessionQueryRequest::session_history(
                "owner", id,
            );
            assert!(matches!(
                tokio::task::spawn_blocking(move || query_handler.query(query))
                    .await
                    .unwrap(),
                Err(HostSessionFault::Unsupported(_))
            ));
        }
        for (owner, id) in [
            ("another-machine", "discovered:codex:owner:history"),
            ("owner", "discovered:codex:another-machine:foreign"),
            ("owner", "peer:another-machine:history"),
            ("owner", "ambiguous"),
        ] {
            for query in [
                pharos_protocol::host_session::HostSessionQueryRequest::session_config(owner, id),
                pharos_protocol::host_session::HostSessionQueryRequest::session_history(owner, id),
            ] {
                let query_handler = handler.clone();
                assert!(matches!(
                    tokio::task::spawn_blocking(move || query_handler.query(query))
                        .await
                        .unwrap(),
                    Err(HostSessionFault::InvalidRequest(_))
                ));
            }
        }
        assert!(store.list_session_metadata().unwrap().is_empty());
        let id = "discovered:codex:owner:history";
        let response = invoke("owner", id, HostSessionActionPayload::Revive)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.session_id, id);
        assert_eq!(
            store
                .get_session_metadata(id)
                .unwrap()
                .unwrap()
                .native_id
                .as_deref(),
            Some("history")
        );
        for id in [
            "discovered:codex:owner:readonly",
            "discovered:claude:owner:unavailable",
        ] {
            assert!(matches!(
                invoke("owner", id, HostSessionActionPayload::Revive)
                    .await
                    .unwrap(),
                Err(HostSessionFault::Unsupported(_))
            ));
        }
        for (owner, id) in [
            ("another-machine", id),
            ("owner", "peer:another-machine:history"),
            ("owner", "discovered:codex:another-machine:foreign"),
            ("owner", "ambiguous"),
        ] {
            assert!(matches!(
                invoke(owner, id, HostSessionActionPayload::Revive)
                    .await
                    .unwrap(),
                Err(HostSessionFault::InvalidRequest(_))
            ));
        }
        assert!(matches!(
            invoke("owner", "missing", HostSessionActionPayload::Revive)
                .await
                .unwrap(),
            Err(HostSessionFault::UnknownSession(_))
        ));
        assert!(matches!(
            invoke(
                "owner",
                "discovered:codex:owner:readonly",
                HostSessionActionPayload::SendMessage {
                    text: "must not start".into(),
                    request_id: None
                }
            )
            .await
            .unwrap(),
            Err(HostSessionFault::UnknownSession(_))
        ));
        assert_eq!(store.list_session_metadata().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn historical_resume_http_preserves_owner_native_identity_and_refuses_read_only() {
        use axum::{
            body::Body,
            http::{Request, StatusCode},
        };
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        for record in [
            historical_record("codex", "http-history", false),
            historical_record("codex", "readonly", true),
            historical_record("claude", "unavailable", false),
            historical_record("codex", "ambiguous", false),
            historical_record("dsh", "ambiguous", false),
        ] {
            store.upsert_discovered_session(&record).unwrap();
        }
        let events = crate::EventBus::new(16);
        let service = crate::RealSessionService::with_live_adapter_on_host(
            "owner",
            Box::new(historical_router(store.clone())),
            pharos_goals::open_goals_db(dir.path()).unwrap(),
            events.clone(),
            "auto",
        )
        .with_lifecycle_store(store.clone());
        let app = crate::api_router(crate::AppState::new(
            Arc::new(crate::SqliteChatStore::open_in_memory().unwrap()),
            Arc::new(service),
            events,
        ));
        let id = "discovered:codex:owner:http-history";
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/sessions/{id}/revive"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        let actual_status = response.status();
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(actual_status, StatusCode::OK, "{body}");
        assert_eq!(body["sessionId"], id);
        let meta = store.get_session_metadata(id).unwrap().unwrap();
        assert_eq!(meta.agent_type, "codex");
        assert_eq!(meta.host_id, "owner");
        assert_eq!(meta.native_id.as_deref(), Some("http-history"));
        for (target, status, code) in [
            (
                "discovered:codex:owner:readonly",
                StatusCode::BAD_GATEWAY,
                "unsupportedOperation",
            ),
            (
                "discovered:claude:owner:unavailable",
                StatusCode::BAD_GATEWAY,
                "unsupportedOperation",
            ),
            ("ambiguous", StatusCode::BAD_REQUEST, "invalidRequest"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/v1/sessions/{target}/revive"))
                        .header("content-type", "application/json")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            let actual_status = response.status();
            let body: serde_json::Value =
                serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(actual_status, status, "{body}");
            assert_eq!(body["error"]["code"], code);
            assert!(store.get_session_metadata(target).unwrap().is_none());
        }
        assert_eq!(store.list_session_metadata().unwrap().len(), 1);
    }

    #[test]
    fn named_instances_namespace_identical_native_ids_and_resume_by_public_id() {
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        let adapters = || {
            let mut entries: HashMap<String, Box<dyn SessionAdapter>> = HashMap::new();
            for id in ["acp:a", "acp:b"] {
                entries.insert(
                    id.into(),
                    Box::new(StubAdapter {
                        kind: AdapterKind::Acp,
                        label: "same",
                    }),
                );
            }
            entries
        };
        let mut router =
            MultiProviderAdapter::new(adapters(), "acp:a").with_lifecycle_store(store.clone());
        let request = StartSessionRequest {
            workspace_path: "/tmp".into(),
            model: None,
            mode: None,
        };
        let a = router
            .start_session_for_instance("a", request.clone())
            .unwrap();
        let b = router
            .start_session_for_instance("b", request.clone())
            .unwrap();
        assert_ne!(a.session_id, b.session_id);
        assert_eq!(
            router.native_session_id(&a.session_id),
            router.native_session_id(&b.session_id)
        );
        for (session, instance) in [(&a, "a"), (&b, "b")] {
            store
                .upsert_session_metadata(&SessionMetadataRecord {
                    session_id: session.session_id.clone(),
                    host_id: "local".into(),
                    agent_type: format!("acp:{instance}"),
                    workspace_path: "/tmp".into(),
                    native_id: Some("vendor-same".into()),
                    mode: None,
                    model: None,
                    title: String::new(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .unwrap();
        }
        let mut reopened =
            MultiProviderAdapter::new(adapters(), "acp:a").with_lifecycle_store(store);
        assert_eq!(
            reopened
                .resume_session_for(&a.session_id, request.clone(), "vendor-same")
                .unwrap()
                .session_id,
            a.session_id
        );
        assert_eq!(
            reopened
                .resume_session_for(&b.session_id, request, "vendor-same")
                .unwrap()
                .session_id,
            b.session_id
        );
        assert_eq!(reopened.resolve_provider(&a.session_id).unwrap(), "acp:a");
        assert_eq!(reopened.resolve_provider(&b.session_id).unwrap(), "acp:b");
    }

    #[test]
    fn historical_provider_aliases_do_not_cross_vendor_or_cursor_transport() {
        let store = Arc::new(LifecycleStore::open_in_memory().unwrap());
        for (id, provider) in [("gemini-old", "gemini"), ("gemini-cli-old", "gemini-cli"),
            ("cursor-cli-old", "cursor-cli"), ("cursor-argv-old", "cursor-argv"), ("cursor-acp-old", "cursor_acp")] {
            store.upsert_session_metadata(&SessionMetadataRecord {
                session_id: id.into(), host_id: "local".into(), agent_type: provider.into(),
                workspace_path: "/repo".into(), native_id: Some("native".into()), mode: None,
                model: None, title: "History".into(), created_at_ms: 1, updated_at_ms: 1,
            }).unwrap();
        }
        let mut adapters: HashMap<String, Box<dyn SessionAdapter>> = HashMap::new();
        for (key, kind) in [("agy", AdapterKind::Agy), ("cursor", AdapterKind::Cursor), ("cursor-acp", AdapterKind::CursorAcp)] {
            adapters.insert(key.into(), Box::new(StubAdapter { kind, label: "test" }));
        }
        let router = MultiProviderAdapter::new(adapters, "agy").with_lifecycle_store(store);
        assert!(router.resolve_provider("gemini-old").is_err());
        assert!(router.resolve_provider("gemini-cli-old").is_err());
        assert_eq!(router.resolve_provider("cursor-cli-old").unwrap(), "cursor");
        assert_eq!(router.resolve_provider("cursor-argv-old").unwrap(), "cursor");
        assert_eq!(router.resolve_provider("cursor-acp-old").unwrap(), "cursor-acp");
    }

    #[test]
    fn routes_sessions_by_lifecycle_provider_without_cross_talk() {
        let dir = tempfile::tempdir().unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        lifecycle
            .upsert_session_metadata(&SessionMetadataRecord {
                session_id: "s-agy".into(),
                host_id: "local".into(),
                agent_type: "agy".into(),
                workspace_path: "/tmp".into(),
                native_id: Some("agy-native-1".into()),
                mode: Some("safe".into()),
                model: None,
                title: "AGY".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();
        lifecycle
            .upsert_session_metadata(&SessionMetadataRecord {
                session_id: "s-dsh".into(),
                host_id: "local".into(),
                agent_type: "dsh".into(),
                workspace_path: "/tmp".into(),
                native_id: Some("dsh-native-1".into()),
                mode: Some("safe".into()),
                model: None,
                title: "DSH".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();

        let mut adapters: HashMap<String, Box<dyn SessionAdapter>> = HashMap::new();
        adapters.insert(
            "agy".into(),
            Box::new(StubAdapter {
                kind: AdapterKind::Codex,
                label: "agy-impl",
            }),
        );
        adapters.insert(
            "dsh".into(),
            Box::new(StubAdapter {
                kind: AdapterKind::Dsh,
                label: "dsh-impl",
            }),
        );

        let mut router = MultiProviderAdapter::new(adapters, "agy").with_lifecycle_store(lifecycle);
        let t_agy = router
            .send_prompt("s-agy", "hi", PromptMode::Queue)
            .unwrap();
        let t_dsh = router
            .send_prompt("s-dsh", "hi", PromptMode::Queue)
            .unwrap();
        assert_eq!(t_agy.turn_id, "turn-agy-impl");
        assert_eq!(t_dsh.turn_id, "turn-dsh-impl");
        assert!(
            router
                .send_prompt("s-unknown", "hi", PromptMode::Queue)
                .is_err()
        );

        let resumed_dsh = router
            .resume_session(
                StartSessionRequest {
                    workspace_path: "/tmp".into(),
                    model: None,
                    mode: None,
                },
                "dsh-native-1",
            )
            .unwrap();
        assert_eq!(resumed_dsh.session_id, "resumed-dsh-impl");
    }

    #[test]
    fn respond_native_question_routes_only_to_owning_provider_never_broadcasts() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct CountingQuestionAdapter {
            kind: AdapterKind,
            calls: Arc<AtomicUsize>,
        }
        impl SessionAdapter for CountingQuestionAdapter {
            fn kind(&self) -> AdapterKind {
                self.kind
            }
            fn manifest(&self) -> AdapterManifest {
                AdapterManifest {
                    id: self.kind.as_str().to_string(),
                    kind: self.kind,
                    capabilities: Default::default(),
                }
            }
            fn start_session(
                &mut self,
                _: StartSessionRequest,
            ) -> Result<StartedSession, AdapterError> {
                unreachable!()
            }
            fn send_prompt(
                &mut self,
                _: &str,
                _: &str,
                _: PromptMode,
            ) -> Result<StartedTurn, AdapterError> {
                unreachable!()
            }
            fn interrupt(&mut self, _: &str) -> Result<InterruptOutcome, AdapterError> {
                unreachable!()
            }
            fn wait_turn(
                &mut self,
                _: &str,
                _: &str,
                _: Duration,
            ) -> Result<TurnOutcome, AdapterError> {
                unreachable!()
            }
            fn read_turns(&mut self, _: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
                Ok(Vec::new())
            }
            fn close(&mut self) {}
            fn respond_native_question(
                &mut self,
                _request: &NativeQuestionRequest,
                _reply: serde_json::Value,
            ) -> Result<(), AdapterError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let lifecycle = Arc::new(LifecycleStore::open_under_data_dir(dir.path()).unwrap());
        lifecycle
            .upsert_session_metadata(&SessionMetadataRecord {
                session_id: "s-dsh-q".into(),
                host_id: "local".into(),
                agent_type: "dsh".into(),
                workspace_path: "/tmp".into(),
                native_id: Some("same-native-id".into()),
                mode: None,
                model: None,
                title: "DSH".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();
        lifecycle
            .upsert_session_metadata(&SessionMetadataRecord {
                session_id: "s-agy-q".into(),
                host_id: "local".into(),
                agent_type: "agy".into(),
                workspace_path: "/tmp".into(),
                native_id: Some("same-native-id".into()),
                mode: None,
                model: None,
                title: "AGY".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();

        let agy_calls = Arc::new(AtomicUsize::new(0));
        let dsh_calls = Arc::new(AtomicUsize::new(0));
        let mut adapters: HashMap<String, Box<dyn SessionAdapter>> = HashMap::new();
        adapters.insert(
            "agy".into(),
            Box::new(CountingQuestionAdapter {
                kind: AdapterKind::Codex,
                calls: Arc::clone(&agy_calls),
            }),
        );
        adapters.insert(
            "dsh".into(),
            Box::new(CountingQuestionAdapter {
                kind: AdapterKind::Dsh,
                calls: Arc::clone(&dsh_calls),
            }),
        );

        let mut router = MultiProviderAdapter::new(adapters, "agy").with_lifecycle_store(lifecycle);
        let req = NativeQuestionRequest {
            native_id: serde_json::json!("q-1"),
            method: "user-questions/request".into(),
            payload: serde_json::json!({}),
            session_id: "s-dsh-q".into(),
        };
        router
            .respond_native_question(&req, serde_json::json!({"answer": "ok"}))
            .unwrap();
        assert_eq!(dsh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(agy_calls.load(Ordering::SeqCst), 0);

        let unknown_req = NativeQuestionRequest {
            session_id: "s-missing".into(),
            ..req
        };
        assert!(
            router
                .respond_native_question(&unknown_req, serde_json::json!({"answer": "ok"}))
                .is_err()
        );
        assert_eq!(dsh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(agy_calls.load(Ordering::SeqCst), 0);
    }
}
