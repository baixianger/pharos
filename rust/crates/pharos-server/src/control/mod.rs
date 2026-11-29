//! Staging only: central control mapping capability. Not integrated.
mod catalog;
pub(crate) mod initializer;
mod postgres;
pub use postgres::{PgControlStore, SessionReservation, SessionReservationError};
mod schema;
#[cfg(test)]
mod tests;

use std::{error::Error, fmt};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlMapping {
    pub organization_id: String,
    pub tenant_id: crate::TenantId,
}

/// A bounded page of authorized reservations, not provisioned tenants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReservationPage {
    pub mappings: Vec<ControlMapping>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlError {
    Denied,
    Conflict,
    Invalid,
    Unavailable,
    UnsupportedSchema,
    AlreadyInitialized,
}
impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Denied => "control access denied",
            Self::Conflict => "control request conflict",
            Self::Invalid => "invalid control request",
            Self::Unavailable => "control unavailable",
            Self::UnsupportedSchema => "unsupported control schema",
            Self::AlreadyInitialized => "control schema already exists",
        })
    }
}
impl Error for ControlError {}

fn valid_input(value: &str, maximum: usize) -> bool {
    !value.is_empty() && value.len() <= maximum && !value.chars().any(char::is_control)
}
