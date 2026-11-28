//! Versioned, domain-separated proof for cloud node enrollment.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrollmentProof {
    pub version: u32,
    pub server_origin: String,
    pub tenant: String,
    pub principal: String,
    pub challenge_id: String,
    pub nonce: String,
    pub expires_at: i64,
    pub local_node_id: String,
    pub public_key: String,
}
impl EnrollmentProof {
    /// Domain tag, then each UTF-8 field as an unsigned 32-bit big-endian length
    /// and bytes; version and expiry use unsigned 32-bit and signed 64-bit BE.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, &'static str> {
        let mut out = b"pharos-node-enrollment\0".to_vec();
        out.extend_from_slice(&self.version.to_be_bytes());
        for field in [
            &self.server_origin,
            &self.tenant,
            &self.principal,
            &self.challenge_id,
            &self.nonce,
        ] {
            append(&mut out, field)?;
        }
        out.extend_from_slice(&self.expires_at.to_be_bytes());
        append(&mut out, &self.local_node_id)?;
        append(&mut out, &self.public_key)?;
        Ok(out)
    }
}
fn append(out: &mut Vec<u8>, field: &str) -> Result<(), &'static str> {
    let len = u32::try_from(field.len()).map_err(|_| "field too long")?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(field.as_bytes());
    Ok(())
}
