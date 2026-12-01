//! Historical shim retained as unreferenced source during the contract migration.
//! AGY now implements `pharos-agent-session::SessionAdapter` directly; this
//! module is not compiled or used by the application.
//!
//! Adapter shims for the web binary's single `Box<dyn SessionAdapter>` roster.
//!
//! `pharos-adapter-agy` mirrors the S5a [`SessionAdapter`] trait because the
//! Phase-0 contracts do not yet export it. The web session service consumes the
//! S5a trait, so this module forwards the mirrored trait through a local newtype
//! (allowed by the orphan rules) and maps its error/type vocabulary 1:1.
//!
//! Cursor ACP and the Claude CLI adapter implement the S5a trait directly and
//! need no shim; only agy's mirrored trait does.

use pharos_adapter_agy::SessionAdapter as AgySessionAdapterTrait;
use pharos_agent_session::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome, TurnStatus,
};
use pharos_api::{AdapterManifest, NativeQuestionRequest};
use pharos_protocol::AdapterKind;

/// Forward an [`pharos_adapter_agy::AgySessionAdapter`] through the S5a trait.
pub struct AgyAdapterShim(pub pharos_adapter_agy::AgySessionAdapter);

fn adapt_error(error: pharos_adapter_agy::AdapterError) -> AdapterError {
    AdapterError::new(error.message).with_pre_send(error.pre_send)
}

fn adapt_status(status: pharos_adapter_agy::TurnStatus) -> TurnStatus {
    match status {
        pharos_adapter_agy::TurnStatus::InProgress => TurnStatus::InProgress,
        pharos_adapter_agy::TurnStatus::Completed => TurnStatus::Completed,
        pharos_adapter_agy::TurnStatus::Failed => TurnStatus::Failed,
        pharos_adapter_agy::TurnStatus::Interrupted => TurnStatus::Interrupted,
        pharos_adapter_agy::TurnStatus::Unknown => TurnStatus::Unknown,
    }
}

fn adapt_outcome(outcome: pharos_adapter_agy::TurnOutcome) -> TurnOutcome {
    TurnOutcome {
        turn_id: outcome.turn_id,
        status: adapt_status(outcome.status),
        raw_status: outcome.raw_status,
        assistant_text: outcome.assistant_text,
        vendor_error: outcome.vendor_error,
        parts: Vec::new(),
    }
}

impl SessionAdapter for AgyAdapterShim {
    fn kind(&self) -> AdapterKind {
        self.0.kind()
    }

    fn manifest(&self) -> AdapterManifest {
        self.0.manifest()
    }

    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        self.0
            .start_session(pharos_adapter_agy::StartSessionRequest {
                workspace_path: request.workspace_path,
                model: request.model,
                mode: request.mode,
            })
            .map(|started| StartedSession {
                session_id: started.session_id,
                vendor_thread_id: started.vendor_thread_id,
            })
            .map_err(adapt_error)
    }

    fn supports_resume(&self) -> bool {
        self.0.supports_resume()
    }

    fn resume_session(
        &mut self,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        self.0
            .resume_session(
                pharos_adapter_agy::StartSessionRequest {
                    workspace_path: request.workspace_path,
                    model: request.model,
                    mode: request.mode,
                },
                vendor_session_id,
            )
            .map(|started| StartedSession {
                session_id: started.session_id,
                vendor_thread_id: started.vendor_thread_id,
            })
            .map_err(adapt_error)
    }

    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        let mode = match mode {
            PromptMode::Queue => pharos_adapter_agy::PromptMode::Queue,
            PromptMode::Steer => pharos_adapter_agy::PromptMode::Steer,
        };
        self.0
            .send_prompt(session_id, prompt, mode)
            .map(|started| StartedTurn {
                session_id: started.session_id,
                turn_id: started.turn_id,
            })
            .map_err(adapt_error)
    }

    fn active_turn_id(&self, session_id: &str) -> Option<String> {
        self.0.active_turn_id(session_id)
    }

    fn supports_correlated_interrupt(&self, session_id: &str) -> bool {
        self.0.supports_correlated_interrupt(session_id)
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        self.0
            .interrupt(session_id)
            .map(|outcome| InterruptOutcome {
                session_id: outcome.session_id,
                turn_id: outcome.turn_id,
                turn_status: outcome.turn_status.map(adapt_status),
            })
            .map_err(adapt_error)
    }

    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: std::time::Duration,
    ) -> Result<TurnOutcome, AdapterError> {
        self.0
            .wait_turn(session_id, turn_id, timeout)
            .map(adapt_outcome)
            .map_err(adapt_error)
    }

    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        self.0
            .read_turns(session_id)
            .map(|turns| turns.into_iter().map(adapt_outcome).collect())
            .map_err(adapt_error)
    }

    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        AgySessionAdapterTrait::take_native_questions(&mut self.0)
    }

    fn take_surface_ingest(&mut self) -> Vec<pharos_api::SurfaceIngestItem> {
        AgySessionAdapterTrait::take_surface_ingest(&mut self.0)
    }

    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: serde_json::Value,
    ) -> Result<(), AdapterError> {
        AgySessionAdapterTrait::respond_native_question(&mut self.0, request, reply)
            .map_err(adapt_error)
    }

    fn close(&mut self) {
        AgySessionAdapterTrait::close(&mut self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shim_maps_every_agy_turn_status() {
        for (agy, expected) in [
            (
                pharos_adapter_agy::TurnStatus::InProgress,
                TurnStatus::InProgress,
            ),
            (
                pharos_adapter_agy::TurnStatus::Completed,
                TurnStatus::Completed,
            ),
            (pharos_adapter_agy::TurnStatus::Failed, TurnStatus::Failed),
            (
                pharos_adapter_agy::TurnStatus::Interrupted,
                TurnStatus::Interrupted,
            ),
            (pharos_adapter_agy::TurnStatus::Unknown, TurnStatus::Unknown),
        ] {
            assert_eq!(adapt_status(agy), expected);
        }
    }
}
