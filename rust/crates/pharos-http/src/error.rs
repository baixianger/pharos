//! Map contract / HTTP-extension errors → HTTP status + JSON `ErrorBody`.
//!
//! Most handlers fail with a frozen [`PharosApiError`]. The web-endpoints
//! stream adds a few *server-side extension* codes (`unsupportedField`,
//! `threadBindingNotFound`, `attachmentNotFound`, `memberNotFound`) without
//! touching the frozen `pharos-api` enum; they carry the same error envelope
//! plus an optional `field`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use pharos_api::{CONTRACTS_VERSION, ErrorBody, PharosApiError};
use pharos_session::SurfaceServiceError;
use serde_json::json;

/// Axum response wrapper around contract errors and HTTP-layer extensions.
#[derive(Debug, Clone)]
pub enum ApiError {
    /// Frozen `pharos-api` contract error.
    Contract(PharosApiError),
    /// Additive server-side error code (see module docs).
    Web {
        status: StatusCode,
        code: &'static str,
        message: String,
        field: Option<String>,
    },
    /// Additive server-side error code with structured JSON details.
    WebDetailed {
        status: StatusCode,
        code: &'static str,
        message: String,
        details: serde_json::Value,
    },
}

impl From<PharosApiError> for ApiError {
    fn from(value: PharosApiError) -> Self {
        Self::Contract(value)
    }
}

/// Map right-panel errors onto the additive HTTP codes.
///
/// Capability honesty is preserved end-to-end: a hidden section becomes an
/// explicit `sectionUnsupported` / `previewUnsupported`, never a fake body, and
/// store/projection failures become an explicit 500 instead of an empty 200.
impl From<SurfaceServiceError> for ApiError {
    fn from(error: SurfaceServiceError) -> Self {
        match error {
            SurfaceServiceError::NotFound { session_id } => Self::surface_not_found(&session_id),
            SurfaceServiceError::SectionUnsupported {
                session_id,
                section,
                capability,
                reason,
            } => Self::section_unsupported(&session_id, section.as_str(), &capability, &reason),
            SurfaceServiceError::ArtifactNotFound { artifact_id } => {
                Self::artifact_not_found(&artifact_id)
            }
            SurfaceServiceError::ContentTooLarge { bytes, limit } => {
                Self::content_too_large(bytes, limit)
            }
            SurfaceServiceError::PreviewUnsupported { session_id, reason } => {
                Self::preview_unsupported(&session_id, &reason)
            }
            SurfaceServiceError::InvalidRequest { message } => {
                Self::Contract(PharosApiError::InvalidRequest { message })
            }
            SurfaceServiceError::Store(error) => {
                Self::backend_error(format!("surface store: {error}"))
            }
            SurfaceServiceError::Projection(error) => {
                Self::backend_error(format!("surface projection: {error}"))
            }
            SurfaceServiceError::Internal { message } => Self::backend_error(message),
        }
    }
}

impl ApiError {
    /// A 400 `invalidRequest` contract error.
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::Contract(PharosApiError::InvalidRequest {
            message: message.into(),
        })
    }

    /// A 502 for an honestly-unsupported feature/field (never a fake success).
    pub fn unsupported_field(field: impl Into<String>, message: impl Into<String>) -> Self {
        let field = field.into();
        Self::Web {
            status: StatusCode::BAD_GATEWAY,
            code: "unsupportedField",
            message: message.into(),
            field: Some(field),
        }
    }

    /// A 404 for a Thread↔session binding that does not exist.
    pub fn thread_binding_not_found(thread_id: &str, member: &str) -> Self {
        Self::Web {
            status: StatusCode::NOT_FOUND,
            code: "threadBindingNotFound",
            message: format!("thread {thread_id} member {member} has no bound session"),
            field: None,
        }
    }

    /// A 404 for an unknown attachment / avatar record.
    pub fn attachment_not_found(id: &str) -> Self {
        Self::Web {
            status: StatusCode::NOT_FOUND,
            code: "attachmentNotFound",
            message: format!("attachment {id} not found"),
            field: None,
        }
    }

    /// A 404 for an unknown member settings record.
    pub fn member_not_found(member_id: &str) -> Self {
        Self::Web {
            status: StatusCode::NOT_FOUND,
            code: "memberNotFound",
            message: format!("member {member_id} not found"),
            field: None,
        }
    }

    /// A 404 for a session that has no right-panel surface snapshot (never a
    /// fabricated empty surface).
    pub fn surface_not_found(session_id: &str) -> Self {
        Self::Web {
            status: StatusCode::NOT_FOUND,
            code: "surfaceNotFound",
            message: format!("session {session_id} has no right-panel surface"),
            field: None,
        }
    }

    /// A 404 for a section the adapter's verified capability matrix hides.
    pub fn section_unsupported(
        session_id: &str,
        section: &str,
        capability: &str,
        reason: &str,
    ) -> Self {
        Self::Web {
            status: StatusCode::NOT_FOUND,
            code: "sectionUnsupported",
            message: format!(
                "session {session_id} section {section} is not available \
                 (capability {capability}): {reason}"
            ),
            field: None,
        }
    }

    /// A 404 for a section name that is not part of the contract at all.
    pub fn unknown_section(name: &str, valid: &str) -> Self {
        Self::Web {
            status: StatusCode::NOT_FOUND,
            code: "sectionUnsupported",
            message: format!("unknown surface section {name:?}; expected one of: {valid}"),
            field: None,
        }
    }

    /// A 404 for an unknown artifact / image id.
    pub fn artifact_not_found(artifact_id: &str) -> Self {
        Self::Web {
            status: StatusCode::NOT_FOUND,
            code: "artifactNotFound",
            message: format!("artifact {artifact_id} not found"),
            field: None,
        }
    }

    /// A 413 for content above the inline HTTP cap (client must not get a
    /// silently truncated body).
    pub fn content_too_large(bytes: u64, limit: u64) -> Self {
        Self::Web {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: "contentTooLarge",
            message: format!("content is {bytes} bytes, above the {limit}-byte inline cap"),
            field: None,
        }
    }

    /// A 404 for a provider without a preview channel (capability honesty).
    pub fn preview_unsupported(session_id: &str, reason: &str) -> Self {
        Self::Web {
            status: StatusCode::NOT_FOUND,
            code: "previewUnsupported",
            message: format!("session {session_id} has no preview channel: {reason}"),
            field: None,
        }
    }

    /// A 500 for a durable-store / projection / internal failure. Never a fake
    /// success: the caller sees the backend error message.
    pub fn backend_error(message: impl Into<String>) -> Self {
        Self::Web {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "backendError",
            message: message.into(),
            field: None,
        }
    }

    pub fn session_active(
        session_id: &str,
        message: impl Into<String>,
        activity: Vec<pharos_api::SessionActivityItem>,
    ) -> Self {
        Self::WebDetailed {
            status: StatusCode::CONFLICT,
            code: "sessionActive",
            message: message.into(),
            details: json!({
                "sessionId": session_id,
                "activity": activity,
            }),
        }
    }

    pub fn idempotency_conflict(message: impl Into<String>) -> Self {
        Self::WebDetailed {
            status: StatusCode::CONFLICT,
            code: "idempotencyConflict",
            message: message.into(),
            details: serde_json::Value::Null,
        }
    }

    pub fn host_not_found(host_id: &str) -> Self {
        Self::WebDetailed {
            status: StatusCode::NOT_FOUND,
            code: "hostNotFound",
            message: format!("unknown host: {host_id}"),
            details: json!({ "hostId": host_id }),
        }
    }

    pub fn host_unreachable(host_id: &str, reason: impl Into<String>) -> Self {
        Self::WebDetailed {
            status: StatusCode::BAD_GATEWAY,
            code: "hostUnreachable",
            message: reason.into(),
            details: json!({ "hostId": host_id }),
        }
    }

    pub fn agent_not_installed(provider: &str) -> Self {
        Self::WebDetailed {
            status: StatusCode::CONFLICT,
            code: "agentNotInstalled",
            message: format!("agent provider `{provider}` is not installed on this host"),
            details: json!({ "provider": provider }),
        }
    }

    pub fn agent_not_logged_in(provider: &str, message: impl Into<String>) -> Self {
        Self::WebDetailed {
            status: StatusCode::CONFLICT,
            code: "agentNotLoggedIn",
            message: message.into(),
            details: json!({ "provider": provider }),
        }
    }

    pub fn directory_unreadable(path: &str, message: impl Into<String>) -> Self {
        Self::WebDetailed {
            status: StatusCode::BAD_REQUEST,
            code: "directoryUnreadable",
            message: message.into(),
            details: json!({ "path": path }),
        }
    }

    pub fn directory_exists(path: &str) -> Self {
        Self::WebDetailed {
            status: StatusCode::CONFLICT,
            code: "directoryExists",
            message: format!("directory already exists: {path}"),
            details: json!({ "path": path }),
        }
    }

    /// Map an `OperationFailed` marker message produced by
    /// [`crate::services::session::unsupported_field`] /
    /// [`crate::services::session::unsupported_operation`] onto the explicit
    /// 502 extension codes; any other contract error keeps its frozen mapping.
    pub fn from_capability_error(error: PharosApiError) -> Self {
        match &error {
            PharosApiError::Conflict { message } => {
                if let Some(rest) =
                    message.strip_prefix(crate::services::IDEMPOTENCY_CONFLICT_PREFIX)
                {
                    return Self::idempotency_conflict(rest);
                }
                if let Some(rest) = message.strip_prefix(crate::services::SESSION_ACTIVE_PREFIX)
                    && let Ok(parsed) =
                        serde_json::from_str::<crate::services::SessionActivePayload>(rest)
                {
                    return Self::session_active(
                        &parsed.session_id,
                        parsed.message,
                        parsed.activity,
                    );
                }
                Self::Contract(error)
            }
            PharosApiError::InvalidRequest { message } => {
                if let Some((path, reason)) = message
                    .strip_prefix(crate::services::DIRECTORY_UNREADABLE_PREFIX)
                    .and_then(|rest| rest.split_once(": "))
                {
                    return Self::directory_unreadable(path, reason);
                }
                Self::Contract(error)
            }
            PharosApiError::OperationFailed { message } => {
                if message == crate::services::NO_ADAPTER_MESSAGE {
                    return Self::Web { status: StatusCode::SERVICE_UNAVAILABLE, code: "notDispatched", message: "Session adapter unavailable".into(), field: None };
                }
                if let Some(rest) = message.strip_prefix(crate::services::UNSUPPORTED_FIELD_PREFIX)
                    && let Some((field, reason)) = rest.split_once("`: ")
                {
                    return Self::unsupported_field(field, reason);
                }
                if let Some(rest) =
                    message.strip_prefix(crate::services::UNSUPPORTED_OPERATION_PREFIX)
                    && let Some((operation, reason)) = rest.split_once("`: ")
                {
                    return Self::Web {
                        status: StatusCode::BAD_GATEWAY,
                        code: "unsupportedOperation",
                        message: reason.to_string(),
                        field: Some(operation.to_string()),
                    };
                }
                Self::Contract(error)
            }
            _ => Self::Contract(error),
        }
    }

    pub fn status(&self) -> StatusCode {
        match self {
            Self::Contract(error) => match error {
                PharosApiError::SessionNotFound { .. }
                | PharosApiError::ThreadNotFound { .. }
                | PharosApiError::ApprovalNotFound { .. } => StatusCode::NOT_FOUND,
                PharosApiError::InvalidRequest { .. } => StatusCode::BAD_REQUEST,
                PharosApiError::Conflict { .. } => StatusCode::CONFLICT,
                PharosApiError::BackendUnreachable { .. }
                | PharosApiError::ConnectionFailed { .. }
                | PharosApiError::OperationFailed { .. } => StatusCode::BAD_GATEWAY,
            },
            Self::Web { status, .. } | Self::WebDetailed { status, .. } => *status,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status();
        match self {
            Self::Contract(error) => {
                let body = ErrorBody::new(error);
                (status, Json(body)).into_response()
            }
            Self::Web {
                code,
                message,
                field,
                ..
            } => {
                let mut error = json!({ "code": code, "message": message });
                if let Some(field) = field {
                    error["field"] = json!(field);
                }
                let body = json!({
                    "error": error,
                    "contractsVersion": CONTRACTS_VERSION,
                });
                (status, Json(body)).into_response()
            }
            Self::WebDetailed {
                code,
                message,
                details,
                ..
            } => {
                let mut error = json!({ "code": code, "message": message });
                if let serde_json::Value::Object(map) = details {
                    for (key, value) in map {
                        error[key] = value;
                    }
                }
                let body = json!({
                    "error": error,
                    "contractsVersion": CONTRACTS_VERSION,
                });
                (status, Json(body)).into_response()
            }
        }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_errors_keep_frozen_status_mapping() {
        assert_eq!(
            ApiError::from(PharosApiError::ThreadNotFound { id: "t".into() }).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            ApiError::from(PharosApiError::InvalidRequest {
                message: "bad".into()
            })
            .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            ApiError::from(PharosApiError::OperationFailed {
                message: "boom".into()
            })
            .status(),
            StatusCode::BAD_GATEWAY
        );
    }

    #[test]
    fn extension_errors_have_explicit_status_and_code() {
        let error = ApiError::from_capability_error(PharosApiError::OperationFailed { message: crate::services::NO_ADAPTER_MESSAGE.into() });
        assert_eq!(error.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(matches!(error, ApiError::Web { code: "notDispatched", .. }));
        let error = ApiError::unsupported_field("model", "adapter cannot change model");
        assert_eq!(error.status(), StatusCode::BAD_GATEWAY);
        let error = ApiError::thread_binding_not_found("t1", "grokbot");
        assert_eq!(error.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn surface_errors_map_to_additive_codes_and_statuses() {
        use pharos_api::SurfaceSectionKind;

        let error = ApiError::from(SurfaceServiceError::NotFound {
            session_id: "s1".into(),
        });
        assert_eq!(error.status(), StatusCode::NOT_FOUND);
        assert!(matches!(
            error,
            ApiError::Web {
                code: "surfaceNotFound",
                ..
            }
        ));

        let error = ApiError::from(SurfaceServiceError::SectionUnsupported {
            session_id: "s1".into(),
            section: SurfaceSectionKind::Todos,
            capability: "unverified".into(),
            reason: "no todo entity".into(),
        });
        assert_eq!(error.status(), StatusCode::NOT_FOUND);
        assert!(matches!(
            error,
            ApiError::Web {
                code: "sectionUnsupported",
                ..
            }
        ));

        let error = ApiError::from(SurfaceServiceError::ArtifactNotFound {
            artifact_id: "a1".into(),
        });
        assert_eq!(error.status(), StatusCode::NOT_FOUND);
        assert!(matches!(
            error,
            ApiError::Web {
                code: "artifactNotFound",
                ..
            }
        ));

        let error = ApiError::from(SurfaceServiceError::ContentTooLarge {
            bytes: 9_000_000,
            limit: 8_388_608,
        });
        assert_eq!(error.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(matches!(
            error,
            ApiError::Web {
                code: "contentTooLarge",
                ..
            }
        ));

        let error = ApiError::from(SurfaceServiceError::PreviewUnsupported {
            session_id: "s1".into(),
            reason: "no preview".into(),
        });
        assert_eq!(error.status(), StatusCode::NOT_FOUND);
        assert!(matches!(
            error,
            ApiError::Web {
                code: "previewUnsupported",
                ..
            }
        ));

        // Invalid requests keep the frozen `400 invalidRequest` contract body.
        let error = ApiError::from(SurfaceServiceError::InvalidRequest {
            message: "bad path".into(),
        });
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        assert!(matches!(
            error,
            ApiError::Contract(PharosApiError::InvalidRequest { .. })
        ));

        // Store/projection/internal failures surface as an explicit 500, never a
        // silent empty 200.
        let error = ApiError::from(SurfaceServiceError::Internal {
            message: "lock poisoned".into(),
        });
        assert_eq!(error.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(matches!(
            error,
            ApiError::Web {
                code: "backendError",
                ..
            }
        ));
    }
}
