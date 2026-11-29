//! Operator-only Product Feedback bindings; no request can supply these values.
use crate::{
    feedback::HostPolicy,
    feedback_runtime::FeedbackRuntime,
    product_feedback_runtime::{
        Binding, OperatorBinding, OperatorProvider, ProductFeedbackRuntime, SecurityAudience,
    },
    worker::WorkerConfig,
};
use pharos_server::{
    collaboration::{ChatActor, ChatActorKind},
    product_feedback::{Config, FixedEvidenceFiles},
};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductFeedbackBinding {
    pub source_tenant: String,
    pub source_channel: String,
    pub maintenance_tenant: String,
    pub maintenance_channel: String,
    pub security_channel: String,
    pub maintainer_principal: String,
    pub maintainer_membership: String,
    pub max_per_day: u32,
    pub max_bytes_per_day: u64,
    pub release_receipt: PathBuf,
    pub verification_receipt: PathBuf,
    pub security_audience: Vec<Audience>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Audience {
    pub principal: String,
    pub membership: String,
    pub role: String,
}

pub fn build(
    config: &WorkerConfig,
    feedback: FeedbackRuntime,
) -> Result<Option<ProductFeedbackRuntime<OperatorProvider>>, &'static str> {
    if config.product_feedback_bindings.is_empty() {
        return Ok(None);
    }
    if !config.enabled {
        return Err("product feedback requires enabled worker");
    }
    let mut operators = Vec::new();
    for item in &config.product_feedback_bindings {
        use pharos_server::agents::Authority as _;
        let authority = pharos_server_http::agents::LiveAuthority {
            bridge: feedback.bridge.clone(),
        };
        if !authority.membership_current(
            &item.maintenance_tenant,
            &item.maintainer_principal,
            &item.maintainer_membership,
        ) {
            return Err("product feedback maintainer unavailable");
        }
        let source = config
            .feedback_bindings
            .iter()
            .find(|v| v.tenant == item.source_tenant && v.channel == item.source_channel)
            .ok_or("product feedback source binding unavailable")?;
        let target = source.publication_binding().target;
        let maintainer = ChatActor {
            kind: ChatActorKind::User,
            actor_id: item.maintainer_principal.clone(),
            owner_principal_id: item.maintainer_principal.clone(),
            membership_instance: item.maintainer_membership.clone(),
            session_ref: None,
        };
        let return_agent = feedback.return_agent(&item.source_tenant, &item.source_channel);
        if source.return_agent_id.is_some() && return_agent.is_none() {
            return Err("product feedback return agent unavailable");
        }
        let binding = Binding {
            source_tenant: item.source_tenant.clone(),
            source_channel: item.source_channel.clone(),
            config: Config {
                maintenance_tenant: item.maintenance_tenant.clone(),
                maintenance_channel: item.maintenance_channel.clone(),
                security_channel: item.security_channel.clone(),
                target,
                max_per_day: item.max_per_day,
                max_bytes_per_day: item.max_bytes_per_day,
                evidence_files: FixedEvidenceFiles {
                    release_receipt: item.release_receipt.clone(),
                    verification_receipt: item.verification_receipt.clone(),
                },
            },
            maintainer,
            return_agent,
        };
        operators.push(OperatorBinding {
            binding,
            security_audience: item
                .security_audience
                .iter()
                .map(|a| SecurityAudience {
                    principal: a.principal.clone(),
                    membership: a.membership.clone(),
                    role: a.role.clone(),
                })
                .collect(),
        });
    }
    let bindings = operators.iter().map(|v| v.binding.clone()).collect();
    let provider = OperatorProvider::new(feedback, operators)?;
    Ok(Some(ProductFeedbackRuntime::new(
        true,
        bindings,
        50,
        config.poll_seconds,
        provider,
    )?))
}
