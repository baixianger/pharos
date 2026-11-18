//! Verified sender identity passed to the shared canonical chat service.

#[derive(Debug, Clone)]
pub struct SenderIdentity {
    pub member_id: String,
    pub nick: String,
}
