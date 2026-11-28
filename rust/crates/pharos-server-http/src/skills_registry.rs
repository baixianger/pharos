//! Super Agent skill store + MCP extension registry (ADR-0022).
//!
//! Channel-scoped; admin approve for installs that add tools/credentials.
//! Secrets are referenced by id only — never logged or returned in skill bodies.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillState {
    Draft,
    Approved,
    Disabled,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillRecord {
    pub id: String,
    pub channel_id: String,
    pub name: String,
    pub description: String,
    pub body_markdown: String,
    pub version: u32,
    pub state: SkillState,
    pub enabled: bool,
    pub checksum: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionKind {
    McpStdio,
    McpHttp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionInstallState {
    PendingApproval,
    Approved,
    Rejected,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionRecord {
    pub id: String,
    pub channel_id: String,
    pub kind: ExtensionKind,
    pub name: String,
    pub endpoint_or_command: String,
    /// Opaque secret reference only.
    pub credential_ref: Option<String>,
    pub state: ExtensionInstallState,
    pub adds_tools: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub at_ms: i64,
    pub actor: String,
    pub action: String,
    pub subject_id: String,
}

#[derive(Default)]
struct RegistryState {
    skills: HashMap<String, SkillRecord>,
    extensions: HashMap<String, ExtensionRecord>,
    audit: Vec<AuditEntry>,
    seq: u64,
}

#[derive(Clone, Default)]
pub struct SkillExtensionRegistry {
    inner: Arc<Mutex<RegistryState>>,
}

impl SkillExtensionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_skill_draft(
        &self,
        channel_id: &str,
        name: &str,
        description: &str,
        body_markdown: &str,
        actor: &str,
    ) -> SkillRecord {
        let mut state = self.inner.lock().expect("registry");
        state.seq = state.seq.saturating_add(1);
        let id = format!("skill-{}", state.seq);
        let checksum = simple_checksum(body_markdown);
        let record = SkillRecord {
            id: id.clone(),
            channel_id: channel_id.to_owned(),
            name: name.to_owned(),
            description: description.to_owned(),
            body_markdown: body_markdown.to_owned(),
            version: 1,
            state: SkillState::Draft,
            enabled: false,
            checksum,
            created_at_ms: now_ms(),
        };
        state.skills.insert(id, record.clone());
        state.audit.push(AuditEntry {
            at_ms: now_ms(),
            actor: actor.to_owned(),
            action: "skill.draft".into(),
            subject_id: record.id.clone(),
        });
        record
    }

    pub fn distill_draft(
        &self,
        channel_id: &str,
        name: &str,
        from_transcript_hint: &str,
        actor: &str,
    ) -> SkillRecord {
        let body = format!(
            "---\nname: {name}\ndescription: Distilled draft (review required)\n---\n\n# {name}\n\nDerived from channel history (hint): {}\n",
            from_transcript_hint.trim()
        );
        self.create_skill_draft(channel_id, name, "Distilled draft", &body, actor)
    }

    pub fn approve_skill(
        &self,
        skill_id: &str,
        actor: &str,
    ) -> Result<SkillRecord, &'static str> {
        let mut state = self.inner.lock().expect("registry");
        let skill = state.skills.get_mut(skill_id).ok_or("notFound")?;
        if skill.state != SkillState::Draft {
            return Err("conflict");
        }
        skill.state = SkillState::Approved;
        skill.enabled = true;
        let out = skill.clone();
        state.audit.push(AuditEntry {
            at_ms: now_ms(),
            actor: actor.to_owned(),
            action: "skill.approve".into(),
            subject_id: skill_id.to_owned(),
        });
        Ok(out)
    }

    pub fn list_enabled_skills(&self, channel_id: &str) -> Vec<SkillRecord> {
        let state = self.inner.lock().expect("registry");
        state
            .skills
            .values()
            .filter(|s| s.channel_id == channel_id && s.enabled && s.state == SkillState::Approved)
            .cloned()
            .collect()
    }

    pub fn skill_ids_for_brief(&self, channel_id: &str) -> Vec<String> {
        self.list_enabled_skills(channel_id)
            .into_iter()
            .map(|s| s.id)
            .collect()
    }

    pub fn register_extension(
        &self,
        channel_id: &str,
        kind: ExtensionKind,
        name: &str,
        endpoint_or_command: &str,
        credential_ref: Option<String>,
        adds_tools: bool,
        actor: &str,
    ) -> Result<ExtensionRecord, &'static str> {
        if let Some(ref secret) = credential_ref {
            if secret.contains("sk-") || secret.contains("token=") {
                return Err("invalidRequest");
            }
        }
        let mut state = self.inner.lock().expect("registry");
        state.seq = state.seq.saturating_add(1);
        let id = format!("ext-{}", state.seq);
        let state_flag = if adds_tools || credential_ref.is_some() {
            ExtensionInstallState::PendingApproval
        } else {
            ExtensionInstallState::Approved
        };
        let record = ExtensionRecord {
            id: id.clone(),
            channel_id: channel_id.to_owned(),
            kind,
            name: name.to_owned(),
            endpoint_or_command: endpoint_or_command.to_owned(),
            credential_ref,
            state: state_flag,
            adds_tools,
        };
        state.extensions.insert(id, record.clone());
        state.audit.push(AuditEntry {
            at_ms: now_ms(),
            actor: actor.to_owned(),
            action: "extension.register".into(),
            subject_id: record.id.clone(),
        });
        Ok(record)
    }

    pub fn approve_extension(
        &self,
        extension_id: &str,
        actor: &str,
    ) -> Result<ExtensionRecord, &'static str> {
        let mut state = self.inner.lock().expect("registry");
        let ext = state.extensions.get_mut(extension_id).ok_or("notFound")?;
        if ext.state != ExtensionInstallState::PendingApproval {
            return Err("conflict");
        }
        ext.state = ExtensionInstallState::Approved;
        let out = ext.clone();
        state.audit.push(AuditEntry {
            at_ms: now_ms(),
            actor: actor.to_owned(),
            action: "extension.approve".into(),
            subject_id: extension_id.to_owned(),
        });
        Ok(out)
    }

    pub fn audit_log(&self) -> Vec<AuditEntry> {
        self.inner.lock().expect("registry").audit.clone()
    }
}

fn simple_checksum(body: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    body.hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distill_requires_approve_before_brief_ids() {
        let reg = SkillExtensionRegistry::new();
        let draft = reg.distill_draft("c1", "ship-checklist", "repeated release steps", "sa");
        assert_eq!(draft.state, SkillState::Draft);
        assert!(reg.skill_ids_for_brief("c1").is_empty());
        let approved = reg.approve_skill(&draft.id, "admin").unwrap();
        assert!(approved.enabled);
        assert_eq!(reg.skill_ids_for_brief("c1"), vec![draft.id]);
    }

    #[test]
    fn extension_with_tools_stays_pending_until_admin_approve() {
        let reg = SkillExtensionRegistry::new();
        let ext = reg
            .register_extension(
                "c1",
                ExtensionKind::McpHttp,
                "docs",
                "https://mcp.example/mcp",
                Some("secret:mcp-docs".into()),
                true,
                "admin",
            )
            .unwrap();
        assert_eq!(ext.state, ExtensionInstallState::PendingApproval);
        assert!(reg
            .register_extension(
                "c1",
                ExtensionKind::McpHttp,
                "bad",
                "https://x",
                Some("sk-live".into()),
                true,
                "admin",
            )
            .is_err());
        let approved = reg.approve_extension(&ext.id, "admin").unwrap();
        assert_eq!(approved.state, ExtensionInstallState::Approved);
        assert!(reg
            .audit_log()
            .iter()
            .any(|e| e.action == "extension.approve"));
    }
}
