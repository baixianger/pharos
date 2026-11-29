use super::{AddMemberInput, EndpointContext, OrganizationPlugin};
use better_auth_core::endpoint_input::ValidatedBody;
use better_auth_core::{
    AuthContext, AuthError, AuthRecordFields, AuthRequest, AuthResponse, AuthResult, AuthRoute,
    AuthSchema, FieldValue, FromFieldMap, HttpMethod, NativeRequest,
};
use serde_json::Value;

// Application declarations are captured before plugin fields are merged. The
// only supported effective fields are the audited built-in Organization session fields.
fn invitation_field_policies_supported(
    application_user: &better_auth_core::user_fields::UserConfig,
    application_session: &better_auth_core::user_fields::UserConfig,
    effective_user: &better_auth_core::user_fields::UserConfig,
    effective_session: &better_auth_core::user_fields::UserConfig,
    teams: bool,
) -> bool {
    if !application_user.fields().is_empty() || !application_session.fields().is_empty()
        || !effective_user.fields().is_empty() { return false; }
    let fields = effective_session.fields();
    let expected = if teams { 2 } else { 1 };
    fields.len() == expected && fields.contains_key("activeOrganizationId")
        && (teams == fields.contains_key("activeTeamId"))
        && fields.values().all(|f| f.default_value_fn.is_none() && f.on_update.is_none()
            && f.validator.is_none() && f.transform.is_none())
}

pub(crate) fn check_transactional_invitation_fields<S: AuthSchema>(
    config: &crate::plugins::organization::OrganizationConfig,
    context: &AuthContext<S>,
) -> AuthResult<()> {
    if !config.schema.organization.fields().is_empty() || !config.schema.member.fields().is_empty()
        || !config.schema.invitation.fields().is_empty() || !config.schema.team.fields().is_empty()
        || !config.schema.organization_role.fields().is_empty() {
        return Err(AuthError::config("Transactional invitation organization fields unsupported"));
    }
    let application_user = context.extensions
        .get::<better_auth_core::plugin_runtime::ApplicationUserFields>()
        .ok_or_else(|| AuthError::config("Transactional invitation application fields unavailable"))?;
    let application_session = context.extensions
        .get::<better_auth_core::plugin_runtime::ApplicationSessionFields>()
        .ok_or_else(|| AuthError::config("Transactional invitation application fields unavailable"))?;
    if !invitation_field_policies_supported(&application_user.0, &application_session.0,
        &context.config.user, &context.config.session.field_schema(), config.teams.enabled) {
        return Err(AuthError::config("Transactional invitation user session fields unsupported"));
    }
    Ok(())
}

/// An authenticated and validated invite request bound to its originating store.
pub struct PreparedTransactionalInvitation<S: AuthSchema> {
    context: AuthContext<S>,
    plugin: OrganizationPlugin,
    request: AuthRequest,
    session: better_auth_core::session::NativeSessionData,
    body: crate::plugins::organization::types::InviteMemberRequest,
    binding: better_auth_core::store::InvitationStoreBinding,
}
pub struct PreparedTransactionalCancellation<S: AuthSchema> {
    context:AuthContext<S>, plugin:OrganizationPlugin,
    session:better_auth_core::session::NativeSessionData,
    body:crate::plugins::organization::types::CancelInvitationRequest,
    binding:better_auth_core::store::InvitationStoreBinding,
}
impl<S:AuthSchema> PreparedTransactionalCancellation<S> {
    pub fn matches_authority(&self,principal:&str,session_id:&str)->AuthResult<bool> {
        Ok(self.session.user_property("id")?.as_str()==Some(principal)
            && self.session.session_property("id")?.as_str()==Some(session_id))
    }
    pub async fn execute(self,transaction:&dyn better_auth_core::store::AuthTransaction<S>)->AuthResult<Option<better_auth_core::wire::InvitationView>> {
        if !transaction.invitation_binding().is_some_and(|bound|self.binding.same_store(&bound)) {
            return Err(AuthError::config("Invitation transaction store mismatch"));
        }
        crate::plugins::organization::handlers::invitation::cancel_invitation_core_with_transaction(
            &self.body,&self.session,&self.plugin.config,&self.context,Some(transaction)).await
    }
}
impl<S: AuthSchema> PreparedTransactionalInvitation<S> {
    /// Compare, without exposing a session token, with an independently authenticated Host proof.
    pub fn matches_authority(&self, principal: &str, session_id: &str) -> AuthResult<bool> {
        let user = self.session.user_property("id")?;
        let session = self.session.session_property("id")?;
        Ok(user.as_str() == Some(principal) && session.as_str() == Some(session_id))
    }

    /// Commit one prepared operation; a commit error remains explicitly unknown.
    pub(super) async fn commit(self) -> Result<better_auth_core::wire::InvitationView, better_auth_core::store::InvitationTransactionError> {
        use better_auth_core::store::InvitationTransactionError as E;
        let store = self.context.database.clone();
        let value = store.invitation_transaction_boxed(Box::new(move |tx| {
            Box::pin(async move {
                let invitation = self.execute(tx).await?;
                Ok(Box::new(invitation) as better_auth_core::store::BoxedTransactionValue)
            })
        })).await?;
        value.downcast::<better_auth_core::wire::InvitationView>()
            .map(|value| *value)
            .map_err(|_| E::UnknownCommit)
    }

    /// Consume against a same-store typed transaction. Trusted Host integration only;
    /// no raw connection is exposed and the core keeps its fail-closed gate.
    pub async fn execute(self, transaction: &dyn better_auth_core::store::AuthTransaction<S>)
        -> AuthResult<better_auth_core::wire::InvitationView>
    {
        if !transaction.invitation_binding().is_some_and(|bound| self.binding.same_store(&bound)) {
            return Err(AuthError::config("Invitation transaction store mismatch"));
        }
        crate::plugins::organization::handlers::invitation::invite_member_core_with_transaction(
            &self.body, &self.session, &self.plugin.config, &self.context,
            Some(&self.request), Some(transaction),
        ).await
    }
}

enum MemberInput {
    Json(Option<Value>),
    Native(FieldValue),
}

/// The registered pathless organization endpoint and its captured configuration.
pub struct OrganizationApi<'a, S: AuthSchema> {
    plugin: OrganizationPlugin,
    context: &'a AuthContext<S>,
    source: NativeRequest<'a>,
    transaction: Option<&'a dyn better_auth_core::store::AuthTransaction<S>>,
}

impl<'a, S: AuthSchema> OrganizationApi<'a, S> {
    /// Bind the organization configuration installed on this auth instance.
    pub fn from_context(context: &'a AuthContext<S>) -> AuthResult<Self> {
        let plugin = context
            .extensions
            .get::<OrganizationPlugin>()
            .ok_or_else(|| AuthError::config("OrganizationPlugin is not registered"))?;
        Ok(Self::with_plugin(plugin.clone(), context))
    }

    pub(super) fn with_plugin(plugin: OrganizationPlugin, context: &'a AuthContext<S>) -> Self {
        Self {
            plugin,
            context,
            source: NativeRequest::default(),
            transaction: None,
        }
    }

    /// Keep the resolved runtime and the active database transaction.
    pub fn from_endpoint(endpoint: &EndpointContext<'a, S>) -> AuthResult<Self> {
        let mut api = Self::from_context(endpoint.auth)?;
        api.transaction = endpoint.transaction;
        Ok(api)
    }

    /// Supply native Request and headers independently without importing ambient HTTP input.
    pub fn with_request(mut self, source: NativeRequest<'a>) -> Self {
        self.source = source;
        self
    }

    fn link_only_binding(&self)->AuthResult<better_auth_core::store::InvitationStoreBinding> {
        let config = &self.plugin.config;
        if config.dynamic_access_control || config.roles.is_some() || config.ac.is_some() {
            return Err(AuthError::config("Transactional invitation dynamic rbac unsupported"));
        }
        if config.membership_limit_callback.is_some() || config.hooks.is_some() || config.policy.is_some()
            || config.send_invitation_email.is_some() || config.teams.maximum_members_per_team_callback.is_some() {
            return Err(AuthError::config("Transactional invitation configured callbacks unsupported"));
        }
        if self.context.extensions.get::<std::sync::Arc<crate::plugins::organization::OrganizationCallbacks<S>>>().is_some() {
            return Err(AuthError::config("Transactional invitation callback extension unsupported"));
        }
        check_transactional_invitation_fields(config, self.context)?;
        let dispatcher = self.context.extensions
            .get::<std::sync::Arc<better_auth_core::endpoint_dispatch::EndpointDispatcher<S>>>()
            .ok_or_else(|| AuthError::config("Invitation dispatcher unavailable"))?;
        let allowed = [
            std::any::TypeId::of::<crate::plugins::email_password::EmailPasswordPlugin>(),
            std::any::TypeId::of::<crate::plugins::session_management::SessionManagementPlugin>(),
            std::any::TypeId::of::<crate::plugins::device_authorization::DeviceAuthorizationPlugin>(),
            std::any::TypeId::of::<crate::plugins::organization::OrganizationPlugin>(),
        ];
        if !dispatcher.allows_link_only_invitation(&allowed) {
            return Err(AuthError::config("Invitation endpoint callbacks unsupported"));
        }
        self.context.database.invitation_binding()
            .ok_or_else(|| AuthError::config("Invitation transaction unsupported"))
    }

    /// Resolve the actual session before acquiring the writer transaction.
    pub async fn prepare_transactional_invitation(
        &self, request: &AuthRequest,
    ) -> AuthResult<PreparedTransactionalInvitation<S>> {
        if request.path() != "/organization/invite-member" || request.method != HttpMethod::Post {
            return Err(AuthError::config("Invitation request route mismatch"));
        }
        if request.virtual_session().is_some() { return Err(AuthError::config("Virtual invitation session unsupported")); }
        let binding=self.link_only_binding()?;
        let session = self.context.require_authoritative_native_session(request).await?;
        let body = crate::plugins::organization::request::read(request, &self.plugin.config.schema)?;
        Ok(PreparedTransactionalInvitation { context: (*self.context).clone(), plugin: self.plugin.clone(),
            request: request.clone(), session, body, binding })
    }
    /// Pre-authenticate a fixed cancellation before taking a Local writer lock.
    pub async fn prepare_transactional_cancellation(&self,request:&AuthRequest)->AuthResult<PreparedTransactionalCancellation<S>> {
        if request.path()!="/organization/cancel-invitation" || request.method!=HttpMethod::Post || request.virtual_session().is_some() {
            return Err(AuthError::config("Invitation cancellation request unsupported"));
        }
        let binding=self.link_only_binding()?;
        let session=self.context.require_authoritative_native_session(request).await?;
        let body=crate::plugins::organization::request::read(request,&self.plugin.config.schema)?;
        Ok(PreparedTransactionalCancellation {context:(*self.context).clone(),plugin:self.plugin.clone(),session,body,binding})
    }

    /// Add a member through global hooks, configured validation, and organization lifecycle hooks.
    /// The result retains endpoint after-hook replacements.
    pub async fn add_member(&self, body: Option<Value>) -> AuthResult<Value> {
        self.add_member_response(MemberInput::Json(body))
            .await?
            .body
            .json()?
            .ok_or_else(|| AuthError::internal("Native addMember returned undefined"))
    }

    pub(super) async fn add_member_value(&self, body: FieldValue) -> AuthResult<FieldValue> {
        self.add_member_response(MemberInput::Native(body))
            .await?
            .body
            .field_value()
    }

    async fn add_member_response(&self, body: MemberInput) -> AuthResult<AuthResponse> {
        let schema = self.plugin.config.schema.member.clone();
        let route = AuthRoute::server_only(HttpMethod::Post, "addMember")
            .body_validator(move |request| validate(request, &schema));
        let handler = |request: AuthRequest, context: std::sync::Arc<AuthContext<S>>| async move {
            let input = request
                .validated_body::<AddMemberInput>()
                .ok_or_else(|| AuthError::internal("Missing validated member input"))?;
            let mut endpoint = EndpointContext::native(
                Some(&request),
                request.original_request(),
                request.input_field_value()?,
                &context,
            );
            endpoint.transaction = self.transaction;
            let member = self
                .plugin
                .add_member_core(input.clone(), &request, &endpoint)
                .await?;
            Ok(AuthResponse::native(None, member.field_values()?.into()))
        };
        match body {
            MemberInput::Json(body) => {
                self.context
                    .dispatch_native(self.source, route, body, None, handler)
                    .await
            }
            MemberInput::Native(body) => {
                self.context
                    .dispatch_native_value(self.source, route, body, FieldValue::Undefined, handler)
                    .await
            }
        }
    }
}

pub(super) fn validate(
    request: &AuthRequest,
    schema: &better_auth_core::user_fields::UserConfig,
) -> AuthResult<ValidatedBody> {
    use super::super::input::{self, BaseField};
    let raw = request.input_field_value()?;
    let mut errors = Vec::new();
    let Some(object) = raw.as_object() else {
        return Err(AuthError::RequestValidation {
            message: input::native_invalid_type("body", "object", Some(&raw)),
        });
    };
    let body = input::native_fields(
        schema,
        &object.snapshot_fields()?,
        &[
            ("userId", BaseField::CoercedString, true),
            ("role", BaseField::Roles, true),
            ("organizationId", BaseField::String, false),
            ("teamId", BaseField::String, false),
        ],
        "body",
        false,
        false,
        &mut errors,
    )?;
    input::finish(errors)?;
    Ok(ValidatedBody::native(
        body.clone().into(),
        AddMemberInput::from_field_values(body)?,
    ))
}

#[cfg(test)]
mod transactional_invitation_field_tests {
    use super::invitation_field_policies_supported;
    use better_auth_core::user_fields::{UserConfig,UserFieldConfig};
    #[test]
    fn permits_only_builtin_fields_without_application_overrides_or_callbacks() {
        let empty=UserConfig::default(); let mut effective=UserConfig::default();
        effective.fields_mut().insert("activeOrganizationId".into(), UserFieldConfig::default());
        effective.fields_mut().insert("activeTeamId".into(), UserFieldConfig::default());
        assert!(invitation_field_policies_supported(&empty,&empty,&empty,&effective,true));
        let mut application=UserConfig::default();
        application.fields_mut().insert("activeTeamId".into(), UserFieldConfig::default());
        assert!(!invitation_field_policies_supported(&empty,&application,&empty,&effective,true));
        assert!(!invitation_field_policies_supported(&application,&empty,&empty,&effective,true));
        effective.fields_mut().get_mut("activeTeamId").unwrap().transform=Some(Default::default());
        assert!(!invitation_field_policies_supported(&empty,&empty,&empty,&effective,true));
        effective.fields_mut().remove("activeTeamId");
        assert!(invitation_field_policies_supported(&empty,&empty,&empty,&effective,false));
        assert!(!invitation_field_policies_supported(&empty,&empty,&empty,&effective,true));
    }
}
