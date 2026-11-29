//! Short-lived, in-memory on-demand owner HITL card relay. No card content is
//! written to a Server database. A restart loses requests and is unavailable,
//! never evidence of a decision or provider result.
use std::{collections::HashMap, sync::Mutex};
use uuid::Uuid;

#[derive(Clone, PartialEq, Eq)]
pub struct Scope {
    pub tenant: String,
    pub channel: String,
    pub node: String,
    pub session_ref: String,
    pub grant_id: String,
    pub grant_revision: i64,
    pub human: String,
    pub human_membership: String,
    pub kind: String,
    pub interaction: String,
    pub revision: i64,
    pub fingerprint: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Denied,
    Invalid,
    Conflict,
    Unavailable,
}
/// Revalidate live human/Channel/Node and explicit hitl.read grant on every
/// transition. The authenticated Node and owner are resolved outside request bodies.
pub trait Authority {
    fn authorize(&self, scope: &Scope) -> Result<(), Error>;
}
struct Entry {
    scope: Scope,
    expires: i64,
    epoch: i64,
    state: State,
}
enum State {
    Pending,
    Claimed,
    Ready(String),
}
pub struct Claim {
    pub request_id: String,
    pub scope: Scope,
    pub epoch: i64,
    pub expires: i64,
}
pub struct Relay {
    entries: Mutex<HashMap<String, Entry>>,
    permits: Mutex<HashMap<String, AnswerPermit>>,
}

#[derive(Clone)]
pub struct AnswerPermit {
    scope: Scope,
    expires: i64,
    eligible: bool,
    questions: Vec<AnswerQuestion>,
    context_type: String,
    choices: Vec<String>,
}
impl AnswerPermit {
    pub(crate) fn matches_command(&self, c: &crate::native_human_queue::Command, now: i64, secret: bool) -> bool {
        let s = &self.scope;
        self.eligible
            && self.expires > now
            && self.questions.iter().any(|q| q.secret) == secret
            && s.tenant == c.tenant
            && s.channel == c.channel
            && s.node == c.node
            && s.session_ref == c.session_ref
            && s.grant_id == c.grant_id
            && s.grant_revision == c.grant_revision
            && s.human == c.human
            && s.human_membership == c.human_membership
            && s.kind == c.kind
            && s.interaction == c.interaction
            && s.revision == c.revision
            && s.fingerprint == c.fingerprint
            && (!secret || c.expires_at <= self.expires)
    }
}
/// An exact validated answer, owned in memory and consumed by the queue.
/// It intentionally has no Clone, Debug, serialization, or value hash.
pub struct AuthorizedEphemeralAnswer {
    permit: AnswerPermit,
    answer: String,
}
impl AuthorizedEphemeralAnswer {
    pub(crate) fn into_answer(
        self,
        c: &crate::native_human_queue::Command,
        now: i64,
    ) -> Result<String, Error> {
        if !self.permit.matches_command(c, now, true) {
            return Err(Error::Denied);
        }
        Ok(self.answer)
    }
}

/// Validated nonsecret answer; consumed by durable queue admission. No public
/// constructor, Clone, Debug or serialization of answer values.
pub struct AuthorizedDurableAnswer {
    permit: AnswerPermit,
    answer: String,
}
impl AuthorizedDurableAnswer {
    pub(crate) fn verify(&self, c: &crate::native_human_queue::Command, now: i64) -> Result<(), Error> {
        if !self.permit.matches_command(c, now, false) || self.answer != c.answer_json {
            return Err(Error::Denied);
        }
        Ok(())
    }
}
// Transitional queue unit tests use this explicit test-only constructor;
// security tests must obtain authorization through Relay::take and the real
// public permit API, never this helper.
#[cfg(test)]
pub(crate) fn synthetic_durable_proof(c: &crate::native_human_queue::Command) -> AuthorizedDurableAnswer {
    AuthorizedDurableAnswer {
        permit: AnswerPermit { scope: Scope { tenant:c.tenant.clone(), channel:c.channel.clone(), node:c.node.clone(), session_ref:c.session_ref.clone(), grant_id:c.grant_id.clone(), grant_revision:c.grant_revision, human:c.human.clone(), human_membership:c.human_membership.clone(), kind:c.kind.clone(), interaction:c.interaction.clone(), revision:c.revision, fingerprint:c.fingerprint.clone() }, expires:c.expires_at.saturating_add(1), eligible:true, questions:Vec::new(), context_type:String::new(), choices:Vec::new() },
        answer:c.answer_json.clone(),
    }
}

// Only the minimum card schema needed for future ephemeral answer validation is
// retained in memory. It deliberately excludes question text and answer values.
#[derive(Clone, PartialEq, Eq)]
struct AnswerQuestion {
    id: String,
    secret: bool,
    secret_known: bool,
    allows_free_text: bool,
    multiple: bool,
    options: Vec<String>,
}

fn answer_questions(card: &serde_json::Value) -> Result<Vec<AnswerQuestion>, Error> {
    let questions = card
        .get("context")
        .and_then(|v| v.get("questions"))
        .and_then(|v| v.as_array())
        .ok_or(Error::Invalid)?;
    if questions.is_empty() || questions.len() > 64 {
        return Err(Error::Invalid);
    }
    let mut result: Vec<AnswerQuestion> = Vec::with_capacity(questions.len());
    for q in questions {
        let id = q
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty() && v.len() <= 512)
            .ok_or(Error::Invalid)?;
        if result.iter().any(|existing| existing.id == id) {
            return Err(Error::Invalid);
        }
        let flag = |first: &str, second: &str| -> Result<bool, Error> {
            match q.get(first).or_else(|| q.get(second)) {
                None => Ok(false),
                Some(v) => v.as_bool().ok_or(Error::Invalid),
            }
        };
        let secret = flag("secret", "isSecret")?;
        let explicit_free_text = q.get("allowFreeText").or_else(|| q.get("allowsFreeText"));
        let multiple = flag("multiSelect", "isMultiSelect")?;
        let values = q
            .get("options")
            .and_then(|v| v.as_array())
            .ok_or(Error::Invalid)?;
        if values.len() > 64 {
            return Err(Error::Invalid);
        }
        let mut options = Vec::with_capacity(values.len());
        for value in values {
            let option = value
                .as_str()
                .or_else(|| value.get("id").and_then(|v| v.as_str()))
                .filter(|s| !s.is_empty() && s.len() <= 512)
                .ok_or(Error::Invalid)?;
            if options.iter().any(|s| s == option) {
                return Err(Error::Invalid);
            }
            options.push(option.to_owned());
            // Native Question accepts either the option ID or display label.
            if card.get("kind").and_then(|v| v.as_str()) == Some("question") {
                if let Some(label) = value.get("label").and_then(|v| v.as_str()) {
                    if !label.is_empty()
                        && label.len() <= 512
                        && !options.iter().any(|s| s == label)
                    {
                        options.push(label.to_owned());
                    }
                }
            }
        }
        let allows_free_text = match explicit_free_text {
            Some(value) => value.as_bool().ok_or(Error::Invalid)?,
            None => {
                card.get("kind").and_then(|v| v.as_str()) == Some("approval") && options.is_empty()
            }
        };
        result.push(AnswerQuestion {
            id: id.into(),
            secret,
            secret_known: q.get("secret").or_else(|| q.get("isSecret")).and_then(|v| v.as_bool()).is_some(),
            allows_free_text,
            multiple,
            options,
        });
    }
    Ok(result)
}
impl Default for Relay {
    fn default() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            permits: Mutex::new(HashMap::new()),
        }
    }
}
impl Relay {
    pub fn sweep(&self, now: i64) -> Result<(), Error> {
        self.entries
            .lock()
            .map_err(|_| Error::Unavailable)?
            .retain(|_, e| e.expires > now);
        self.permits
            .lock()
            .map_err(|_| Error::Unavailable)?
            .retain(|_, permit| permit.expires > now);
        Ok(())
    }
    pub fn request(
        &self,
        authority: &impl Authority,
        scope: Scope,
        now: i64,
    ) -> Result<String, Error> {
        if [
            &scope.tenant,
            &scope.channel,
            &scope.node,
            &scope.session_ref,
            &scope.grant_id,
            &scope.human,
            &scope.human_membership,
            &scope.kind,
            &scope.interaction,
            &scope.fingerprint,
        ]
        .iter()
        .any(|v| v.is_empty() || v.len() > 512)
            || !matches!(scope.kind.as_str(), "approval" | "question")
            || scope.grant_revision < 1
            || scope.revision < 1
        {
            return Err(Error::Invalid);
        }
        authority.authorize(&scope)?;
        let mut entries = self.entries.lock().map_err(|_| Error::Unavailable)?;
        entries.retain(|_, e| e.expires > now);
        if entries.len() >= 256 {
            return Err(Error::Unavailable);
        }
        let id = Uuid::new_v4().to_string();
        entries.insert(
            id.clone(),
            Entry {
                scope,
                expires: now + 30,
                epoch: 0,
                state: State::Pending,
            },
        );
        Ok(id)
    }
    pub fn claim(
        &self,
        authority: &impl Authority,
        tenant: &str,
        node: &str,
        now: i64,
    ) -> Result<Option<Claim>, Error> {
        let mut entries = self.entries.lock().map_err(|_| Error::Unavailable)?;
        entries.retain(|_, e| e.expires > now);
        let mut keys: Vec<String> = entries
            .iter()
            .filter(|(_, e)| {
                e.scope.tenant == tenant
                    && e.scope.node == node
                    && matches!(e.state, State::Pending)
            })
            .map(|(id, _)| id.clone())
            .collect();
        keys.sort();
        let mut unavailable = false;
        for id in keys {
            let decision = authority.authorize(&entries.get(&id).ok_or(Error::Unavailable)?.scope);
            match decision {
                Ok(()) => {
                    let e = entries.get_mut(&id).ok_or(Error::Unavailable)?;
                    e.epoch += 1;
                    e.state = State::Claimed;
                    return Ok(Some(Claim {
                        request_id: id,
                        scope: e.scope.clone(),
                        epoch: e.epoch,
                        expires: e.expires,
                    }));
                }
                Err(Error::Denied) => {
                    entries.remove(&id);
                }
                Err(_) => unavailable = true,
            }
        }
        if unavailable {
            Err(Error::Unavailable)
        } else {
            Ok(None)
        }
    }
    pub fn complete(
        &self,
        authority: &impl Authority,
        tenant: &str,
        node: &str,
        id: &str,
        epoch: i64,
        card_json: String,
        now: i64,
    ) -> Result<(), Error> {
        if card_json.is_empty() || card_json.len() > 16384 {
            return Err(Error::Invalid);
        }
        let mut entries = self.entries.lock().map_err(|_| Error::Unavailable)?;
        let e = entries.get_mut(id).ok_or(Error::Unavailable)?;
        if e.expires <= now
            || e.scope.tenant != tenant
            || e.scope.node != node
            || e.epoch != epoch
            || !matches!(e.state, State::Claimed)
        {
            return Err(Error::Conflict);
        }
        authority.authorize(&e.scope)?;
        let value: serde_json::Value =
            serde_json::from_str(&card_json).map_err(|_| Error::Invalid)?;
        if value.get("interactionId").and_then(|v| v.as_str()) != Some(e.scope.interaction.as_str())
            || value.get("kind").and_then(|v| v.as_str()) != Some(e.scope.kind.as_str())
            || value.get("revision").and_then(|v| v.as_i64()) != Some(e.scope.revision)
            || value.get("fingerprint").and_then(|v| v.as_str())
                != Some(e.scope.fingerprint.as_str())
        {
            return Err(Error::Conflict);
        }
        let sanitized = sanitize(value)?;
        let sanitized = serde_json::to_string(&sanitized).map_err(|_| Error::Invalid)?;
        e.state = State::Ready(sanitized);
        Ok(())
    }
    /// Return once only, after revalidating the original authenticated human.
    pub fn take(
        &self,
        authority: &impl Authority,
        tenant: &str,
        human: &str,
        membership: &str,
        id: &str,
        now: i64,
    ) -> Result<Option<String>, Error> {
        let mut entries = self.entries.lock().map_err(|_| Error::Unavailable)?;
        let e = entries.get(id).ok_or(Error::Unavailable)?;
        if e.expires <= now
            || e.scope.tenant != tenant
            || e.scope.human != human
            || e.scope.human_membership != membership
        {
            return Err(Error::Denied);
        }
        authority.authorize(&e.scope)?;
        if !matches!(e.state, State::Ready(_)) {
            return Ok(None);
        }
        let e = entries.remove(id).ok_or(Error::Unavailable)?;
        if let State::Ready(card) = e.state {
            let value: serde_json::Value =
                serde_json::from_str(&card).map_err(|_| Error::Invalid)?;
            let questions = if value
                .get("context")
                .and_then(|v| v.get("questions"))
                .is_some()
            {
                answer_questions(&value).ok()
            } else {
                Some(Vec::new())
            };
            let eligible = questions.is_some()
                && value.get("state").and_then(|v| v.as_str()) == Some("pending")
                && value.get("withdrawn").and_then(|v| v.as_bool()) == Some(false)
                && value.get("deliveryState").and_then(|v| v.as_str()) == Some("pending")
                && (e.scope.kind != "approval"
                    || value
                        .get("availableChoices")
                        .and_then(|v| v.as_array())
                        .is_some_and(|v| !v.is_empty()));
            self.permits.lock().map_err(|_| Error::Unavailable)?.insert(
                id.into(),
                AnswerPermit {
                    scope: e.scope,
                    expires: e.expires,
                    eligible,
                    questions: questions.unwrap_or_default(),
                    context_type: value
                        .get("context")
                        .and_then(|v| v.get("type"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_owned(),
                    choices: value
                        .get("availableChoices")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default(),
                },
            );
            Ok(Some(card))
        } else {
            Err(Error::Unavailable)
        }
    }
    /// Permit is granted only after the owner actually retrieved this exact card.
    /// Secret answers are not eligible for server-durable transit.
    pub fn authorize_answer(
        &self,
        authority: &impl Authority,
        id: &str,
        scope: &Scope,
        now: i64,
    ) -> Result<(), Error> {
        let permits = self.permits.lock().map_err(|_| Error::Unavailable)?;
        let permit = permits.get(id).ok_or(Error::Unavailable)?;
        if permit.expires <= now
            || &permit.scope != scope
            || !permit.eligible
            || permit.questions.iter().any(|q| q.secret)
        {
            return Err(Error::Denied);
        }
        authority.authorize(scope)
    }

    /// Bind a durable payload to the retrieved nonsecret card and exact scope.
    pub fn authorize_durable_answer(
        &self, authority: &impl Authority, id: &str, scope: &Scope,
        answer: &serde_json::Value, now: i64,
    ) -> Result<AuthorizedDurableAnswer, Error> {
        let permits = self.permits.lock().map_err(|_| Error::Unavailable)?;
        let permit = permits.get(id).ok_or(Error::Unavailable)?;
        if permit.expires <= now || &permit.scope != scope || !permit.eligible
            || permit.questions.iter().any(|q| q.secret || !q.secret_known) { return Err(Error::Denied); }
        match (scope.kind.as_str(), permit.context_type.as_str()) {
            ("approval", "structuredQuestionnaire") => {
                let object = answer.as_object().ok_or(Error::Invalid)?;
                if object.len() == 1 && object.get("decision").and_then(|v| v.as_str()).is_some_and(|d| permit.choices.iter().any(|choice| choice == d)) {
                    // The native decision contract permits no questionnaire answers.
                } else {
                    validate_questionnaire_answer(permit, scope, answer, false)?;
                }
            },
            ("approval", "toolPermission") if answer.as_object().is_some_and(|o| !o.contains_key("questionnaireAnswers")) => {},
            ("question", "question") => {},
            _ => return Err(Error::Invalid),
        }
        authority.authorize(scope)?;
        let answer = serde_json::to_string(answer).map_err(|_| Error::Invalid)?;
        if answer.len() > 16384 { return Err(Error::Invalid); }
        Ok(AuthorizedDurableAnswer { permit: permit.clone(), answer })
    }

    /// Read-only validation for a secret card. This does not grant transit;
    /// the queue must independently enforce the opt-in capability and fence.
    pub fn authorize_ephemeral_answer(
        &self,
        authority: &impl Authority,
        id: &str,
        scope: &Scope,
        answer: &serde_json::Value,
        now: i64,
    ) -> Result<AuthorizedEphemeralAnswer, Error> {
        let permits = self.permits.lock().map_err(|_| Error::Unavailable)?;
        let permit = permits.get(id).ok_or(Error::Unavailable)?;
        if permit.expires <= now
            || &permit.scope != scope
            || !permit.eligible
            || !permit.questions.iter().any(|q| q.secret)
        {
            return Err(Error::Denied);
        }
        validate_questionnaire_answer(permit, scope, answer, true)?;
        authority.authorize(scope)?;
        let answer = serde_json::to_string(answer).map_err(|_| Error::Invalid)?;
        if answer.len() > 16384 {
            return Err(Error::Invalid);
        }
        Ok(AuthorizedEphemeralAnswer {
            permit: permit.clone(),
            answer,
        })
    }
}

fn validate_questionnaire_answer(permit: &AnswerPermit, scope: &Scope, answer: &serde_json::Value, strict: bool) -> Result<(), Error> {
        let object = answer.as_object().ok_or(Error::Invalid)?;
        let answer_key = match (scope.kind.as_str(), permit.context_type.as_str()) {
            ("question", "question")
                if object.keys().all(|k| k == "outcome" || k == "answers")
                    && object.get("outcome").and_then(|v| v.as_str()) == Some("answered") =>
            {
                "answers"
            }
            ("approval", "structuredQuestionnaire")
                if object
                    .keys()
                    .all(|k| k == "decision" || k == "questionnaireAnswers")
                    && object.get("decision").and_then(|v| v.as_str()).is_some_and(
                        |decision| permit.choices.iter().any(|choice| choice == decision),
                    ) =>
            {
                "questionnaireAnswers"
            }
            _ => return Err(Error::Invalid),
        };
        let answers = object
            .get(answer_key)
            .and_then(|v| v.as_array())
            .ok_or(Error::Invalid)?;
        if answers.len() > permit.questions.len() {
            return Err(Error::Invalid);
        }
        let mut seen = std::collections::HashSet::new();
        for item in answers {
            let a = item.as_object().ok_or(Error::Invalid)?;
            if a.keys()
                .any(|k| !matches!(k.as_str(), "questionId" | "selected" | "text"))
            {
                return Err(Error::Invalid);
            }
            let qid = a
                .get("questionId")
                .and_then(|v| v.as_str())
                .ok_or(Error::Invalid)?;
            let question = permit
                .questions
                .iter()
                .find(|q| q.id == qid)
                .ok_or(Error::Invalid)?;
            if !seen.insert(qid) || (strict && a.contains_key("text") && !question.allows_free_text) {
                return Err(Error::Invalid);
            }
            if let Some(text) = a.get("text") {
                if !text.as_str().is_some_and(|s| s.len() <= 4096) {
                    return Err(Error::Invalid);
                }
            }
            if let Some(selected) = a.get("selected") {
                let selected = selected.as_array().ok_or(Error::Invalid)?;
                if selected.len() > 64 || (strict && !question.multiple && selected.len() > 1) {
                    return Err(Error::Invalid);
                }
                let mut selected_ids = std::collections::HashSet::new();
                for value in selected {
                    let id = value.as_str().ok_or(Error::Invalid)?;
                    if ((!question.options.is_empty() || strict) && !question.options.iter().any(|option| option == id))
                        || (strict && !selected_ids.insert(id))
                    {
                        return Err(Error::Invalid);
                    }
                }
            }
        }
    Ok(())
}

fn only(value: &mut serde_json::Value, allowed: &[&str]) -> Result<(), Error> {
    let object = value.as_object_mut().ok_or(Error::Invalid)?;
    object.retain(|key, _| allowed.contains(&key.as_str()));
    Ok(())
}
fn sanitize(mut card: serde_json::Value) -> Result<serde_json::Value, Error> {
    only(
        &mut card,
        &[
            "kind",
            "interactionId",
            "revision",
            "fingerprint",
            "state",
            "deliveryState",
            "withdrawn",
            "expiresAt",
            "availableChoices",
            "context",
        ],
    )?;
    let kind = card
        .get("kind")
        .and_then(|v| v.as_str())
        .ok_or(Error::Invalid)?
        .to_owned();
    let ctx = card.get_mut("context").ok_or(Error::Invalid)?;
    let ty = ctx
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or(Error::Invalid)?
        .to_owned();
    match (kind.as_str(), ty.as_str()) {
        ("approval", "toolPermission") => {
            only(ctx, &["type", "toolName", "params", "explanation"])?;
            if !ctx
                .get("toolName")
                .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                || ctx.get("params").is_none()
            {
                return Err(Error::Invalid);
            }
        }
        ("approval", "structuredQuestionnaire") => {
            only(ctx, &["type", "intent", "questions"])?;
            if !ctx.get("intent").is_some_and(|v| v.is_string()) {
                return Err(Error::Invalid);
            }
            sanitize_questions(ctx, "approval")?
        }
        ("question", "question") => {
            only(ctx, &["type", "title", "intent", "questions", "isBlocking"])?;
            if !ctx.get("intent").is_some_and(|v| v.is_string())
                || !ctx.get("isBlocking").is_some_and(|v| v.is_boolean())
            {
                return Err(Error::Invalid);
            }
            sanitize_questions(ctx, "question")?
        }
        _ => return Err(Error::Invalid),
    }
    Ok(card)
}
fn sanitize_questions(ctx: &mut serde_json::Value, kind: &str) -> Result<(), Error> {
    let questions = ctx
        .get_mut("questions")
        .and_then(|v| v.as_array_mut())
        .ok_or(Error::Invalid)?;
    if questions.is_empty() || questions.len() > 64 {
        return Err(Error::Invalid);
    }
    for q in questions {
        // Validate both recognized wire spellings before sanitization drops
        // fields irrelevant to this card kind. Never coerce malformed input.
        for key in ["secret", "isSecret"] {
            if q.get(key).is_some_and(|value| !value.is_boolean()) {
                return Err(Error::Invalid);
            }
        }
        let allowed = if kind == "approval" {
            &[
                "id",
                "question",
                "header",
                "detail",
                "options",
                "optionDetails",
                "isMultiSelect",
                "allowsFreeText",
                "isSecret",
            ][..]
        } else {
            &[
                "id",
                "prompt",
                "header",
                "detail",
                "options",
                "multiSelect",
                "allowFreeText",
                "secret",
                "required",
                "valueSchema",
            ][..]
        };
        only(q, allowed)?;
        if kind == "question" && q.get("options").is_none() {
            q.as_object_mut()
                .ok_or(Error::Invalid)?
                .insert("options".into(), serde_json::json!([]));
        }
        if !q
            .get("id")
            .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
            || !q
                .get(if kind == "approval" {
                    "question"
                } else {
                    "prompt"
                })
                .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
            || !q.get("options").is_some_and(|v| v.is_array())
        {
            return Err(Error::Invalid);
        }
        for key in [
            "optionDetails",
            if kind == "question" {
                "options"
            } else {
                "optionDetails"
            },
        ] {
            if let Some(a) = q.get_mut(key).and_then(|v| v.as_array_mut()) {
                for option in a {
                    only(option, &["id", "label", "description"])?;
                    if !option.get("id").is_some_and(|v| v.is_string())
                        || !option.get("label").is_some_and(|v| v.is_string())
                    {
                        return Err(Error::Invalid);
                    }
                }
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Auth(bool);
    impl Authority for Auth {
        fn authorize(&self, s: &Scope) -> Result<(), Error> {
            if self.0 && s.human == "owner" && s.tenant == "tenant" && s.channel == "channel" {
                Ok(())
            } else {
                Err(Error::Denied)
            }
        }
    }
    fn scope() -> Scope {
        Scope {
            tenant: "tenant".into(),
            channel: "channel".into(),
            node: "node".into(),
            session_ref: "session".into(),
            grant_id: "grant".into(),
            grant_revision: 1,
            human: "owner".into(),
            human_membership: "member".into(),
            kind: "approval".into(),
            interaction: "i".into(),
            revision: 2,
            fingerprint: "f".into(),
        }
    }
    #[test]
    fn owner_read_is_one_shot_scoped_and_revision_bound() {
        let relay = Relay::default();
        let id = relay.request(&Auth(true), scope(), 100).unwrap();
        assert!(
            relay
                .claim(&Auth(true), "tenant", "other", 101)
                .unwrap()
                .is_none()
        );
        let claim = relay
            .claim(&Auth(true), "tenant", "node", 101)
            .unwrap()
            .unwrap();
        assert_eq!(relay.complete(&Auth(true),"tenant","node",&id,claim.epoch,"{\"kind\":\"approval\",\"interactionId\":\"i\",\"revision\":1,\"fingerprint\":\"f\"}".into(),102),Err(Error::Conflict));
        let card = "{\"kind\":\"approval\",\"interactionId\":\"i\",\"revision\":2,\"fingerprint\":\"f\",\"context\":{\"type\":\"toolPermission\",\"toolName\":\"tool\",\"params\":{}}}";
        relay
            .complete(
                &Auth(true),
                "tenant",
                "node",
                &id,
                claim.epoch,
                card.into(),
                102,
            )
            .unwrap();
        assert_eq!(
            relay.take(&Auth(true), "tenant", "other", "member", &id, 103),
            Err(Error::Denied)
        );
        assert_eq!(
            relay.take(&Auth(false), "tenant", "owner", "member", &id, 103),
            Err(Error::Denied)
        );
        assert!(
            relay
                .take(&Auth(true), "tenant", "owner", "member", &id, 103)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            relay.take(&Auth(true), "tenant", "owner", "member", &id, 103),
            Err(Error::Unavailable)
        );
    }
    #[test]
    fn read_permit_expires_with_the_original_card() {
        let relay = Relay::default();
        let scoped = scope();
        let id = relay.request(&Auth(true), scoped.clone(), 100).unwrap();
        let c = relay
            .claim(&Auth(true), "tenant", "node", 101)
            .unwrap()
            .unwrap();
        let card = r#"{"kind":"approval","interactionId":"i","revision":2,"fingerprint":"f","state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["allowedOnce"],"context":{"type":"toolPermission","toolName":"tool","params":{}}}"#;
        relay
            .complete(
                &Auth(true),
                "tenant",
                "node",
                &id,
                c.epoch,
                card.into(),
                102,
            )
            .unwrap();
        relay
            .take(&Auth(true), "tenant", "owner", "member", &id, 103)
            .unwrap();
        assert_eq!(
            relay.authorize_answer(&Auth(true), &id, &scoped, 104),
            Ok(())
        );
        relay.sweep(130).unwrap();
        assert_eq!(
            relay.authorize_answer(&Auth(true), &id, &scoped, 130),
            Err(Error::Unavailable)
        );
    }
    #[test]
    fn secret_card_cannot_authorize_durable_answer() {
        let relay = Relay::default();
        let mut scoped = scope();
        scoped.kind = "question".into();
        let id = relay.request(&Auth(true), scoped.clone(), 100).unwrap();
        let claim = relay
            .claim(&Auth(true), "tenant", "node", 101)
            .unwrap()
            .unwrap();
        let card = r#"{"kind":"question","interactionId":"i","revision":2,"fingerprint":"f","state":"pending","deliveryState":"pending","withdrawn":false,"context":{"type":"question","intent":"question","isBlocking":true,"questions":[{"id":"q","prompt":"Password","secret":true}]}}"#;
        relay
            .complete(
                &Auth(true),
                "tenant",
                "node",
                &id,
                claim.epoch,
                card.into(),
                102,
            )
            .unwrap();
        assert!(
            relay
                .take(&Auth(true), "tenant", "owner", "member", &id, 103)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            relay.authorize_answer(&Auth(true), &id, &scoped, 104),
            Err(Error::Denied)
        );
        let id = relay.request(&Auth(true), scoped.clone(), 105).unwrap();
        let claim = relay
            .claim(&Auth(true), "tenant", "node", 106)
            .unwrap()
            .unwrap();
        let nonsecret = card.replace("\"secret\":true", "\"secret\":false");
        relay
            .complete(
                &Auth(true),
                "tenant",
                "node",
                &id,
                claim.epoch,
                nonsecret,
                107,
            )
            .unwrap();
        relay
            .take(&Auth(true), "tenant", "owner", "member", &id, 108)
            .unwrap();
        assert_eq!(
            relay.authorize_answer(&Auth(true), &id, &scoped, 109),
            Ok(())
        );
    }
    #[test]
    fn ephemeral_permit_uses_read_card_schema_and_rejects_notes_and_wrong_scope() {
        let relay = Relay::default();
        let mut scoped = scope();
        scoped.kind = "question".into();
        let id = relay.request(&Auth(true), scoped.clone(), 100).unwrap();
        let claim = relay
            .claim(&Auth(true), "tenant", "node", 101)
            .unwrap()
            .unwrap();
        let card = r#"{"kind":"question","interactionId":"i","revision":2,"fingerprint":"f","state":"pending","deliveryState":"pending","withdrawn":false,"context":{"type":"question","intent":"question","isBlocking":true,"questions":[{"id":"q","prompt":"Password","secret":true,"allowFreeText":true},{"id":"choice","prompt":"Choice","options":[{"id":"yes","label":"Yes"},{"id":"no","label":"No"}],"multiSelect":false},{"id":"other","prompt":"Other","allowFreeText":true}]}}"#;
        relay
            .complete(
                &Auth(true),
                "tenant",
                "node",
                &id,
                claim.epoch,
                card.into(),
                102,
            )
            .unwrap();
        relay
            .take(&Auth(true), "tenant", "owner", "member", &id, 103)
            .unwrap();
        let answer = serde_json::json!({"outcome":"answered","answers":[{"questionId":"q","text":"synthetic"}]});
        assert!(
            relay
                .authorize_ephemeral_answer(&Auth(true), &id, &scoped, &answer, 104)
                .is_ok()
        );
        let mut mixed = answer.clone();
        mixed["answers"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"questionId":"other","text":"allowed"}));
        assert!(
            relay
                .authorize_ephemeral_answer(&Auth(true), &id, &scoped, &mixed, 104)
                .is_ok()
        );
        mixed["answers"][1]["questionId"] = serde_json::json!("choice");
        assert!(matches!(
            relay.authorize_ephemeral_answer(&Auth(true), &id, &scoped, &mixed, 104),
            Err(Error::Invalid)
        ));
        let mut selected = answer.clone();
        selected["answers"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"questionId":"choice","selected":["yes"]}));
        assert!(
            relay
                .authorize_ephemeral_answer(&Auth(true), &id, &scoped, &selected, 104)
                .is_ok()
        );
        selected["answers"][1]["selected"] = serde_json::json!(["unknown"]);
        assert!(matches!(
            relay.authorize_ephemeral_answer(&Auth(true), &id, &scoped, &selected, 104),
            Err(Error::Invalid)
        ));
        let mut notes = answer.clone();
        notes["notes"] = serde_json::json!("forbidden");
        assert!(matches!(
            relay.authorize_ephemeral_answer(&Auth(true), &id, &scoped, &notes, 104),
            Err(Error::Invalid)
        ));
        let mut wrong = scoped.clone();
        wrong.human = "other".into();
        assert!(matches!(
            relay.authorize_ephemeral_answer(&Auth(true), &id, &wrong, &answer, 104),
            Err(Error::Denied)
        ));
        assert_eq!(
            relay.authorize_answer(&Auth(true), &id, &scoped, 104),
            Err(Error::Denied)
        );
    }
    #[test]
    fn ephemeral_structured_approval_checks_decision_and_questionnaire_schema() {
        let relay = Relay::default();
        let scoped = scope();
        let id = relay.request(&Auth(true), scoped.clone(), 100).unwrap();
        let claim = relay
            .claim(&Auth(true), "tenant", "node", 101)
            .unwrap()
            .unwrap();
        let card = r#"{"kind":"approval","interactionId":"i","revision":2,"fingerprint":"f","state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["allowedOnce","rejected"],"context":{"type":"structuredQuestionnaire","intent":"question","questions":[{"id":"secret","question":"Password","options":[],"isMultiSelect":false,"allowsFreeText":true,"isSecret":true},{"id":"choice","question":"Choose","options":["Yes","No"],"isMultiSelect":false}]}}"#;
        relay
            .complete(
                &Auth(true),
                "tenant",
                "node",
                &id,
                claim.epoch,
                card.into(),
                102,
            )
            .unwrap();
        relay
            .take(&Auth(true), "tenant", "owner", "member", &id, 103)
            .unwrap();
        let answer = serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":[{"questionId":"secret","text":"synthetic"},{"questionId":"choice","selected":["Yes"]}]});
        assert!(
            relay
                .authorize_ephemeral_answer(&Auth(true), &id, &scoped, &answer, 104)
                .is_ok()
        );
        let mut wrong = answer.clone();
        wrong["decision"] = serde_json::json!("allowedAlways");
        assert!(matches!(
            relay.authorize_ephemeral_answer(&Auth(true), &id, &scoped, &wrong, 104),
            Err(Error::Invalid)
        ));
        wrong = answer.clone();
        wrong["questionnaireAnswers"][1]["selected"] = serde_json::json!(["bad"]);
        assert!(matches!(
            relay.authorize_ephemeral_answer(&Auth(true), &id, &scoped, &wrong, 104),
            Err(Error::Invalid)
        ));
        assert_eq!(
            relay.authorize_answer(&Auth(true), &id, &scoped, 104),
            Err(Error::Denied)
        );
    }
    #[test]
    fn denied_and_unavailable_requests_do_not_block_valid_reads() {
        struct Selective;
        impl Authority for Selective {
            fn authorize(&self, s: &Scope) -> Result<(), Error> {
                match s.interaction.as_str() {
                    "denied" => Err(Error::Denied),
                    "unavailable" => Err(Error::Unavailable),
                    _ => Ok(()),
                }
            }
        }
        let relay = Relay::default();
        for id in ["denied", "unavailable", "valid"] {
            let mut s = scope();
            s.interaction = id.into();
            relay.request(&Auth(true), s, 100).unwrap();
        }
        let claim = relay
            .claim(&Selective, "tenant", "node", 101)
            .unwrap()
            .unwrap();
        assert_eq!(claim.scope.interaction, "valid");
        assert_eq!(
            relay.claim(&Selective, "tenant", "node", 102).err(),
            Some(Error::Unavailable)
        );
        assert_eq!(relay.entries.lock().unwrap().len(), 2);
    }
    #[test]
    fn lost_or_expired_request_never_produces_card() {
        let relay = Relay::default();
        let id = relay.request(&Auth(true), scope(), 100).unwrap();
        let claim = relay
            .claim(&Auth(true), "tenant", "node", 101)
            .unwrap()
            .unwrap();
        assert_eq!(
            relay.complete(
                &Auth(true),
                "tenant",
                "node",
                &id,
                claim.epoch,
                "{}".into(),
                130
            ),
            Err(Error::Conflict)
        );
        relay.sweep(130).unwrap();
        assert_eq!(
            relay.take(&Auth(true), "tenant", "owner", "member", &id, 130),
            Err(Error::Unavailable)
        );
    }
// Candidate to append inside native_human_read.rs tests. Uncompiled.
#[test]
fn durable_structured_permit_requires_explicit_nonsecret_and_exact_answer() {
    fn permit(card: serde_json::Value) -> (Relay, String, Scope) {
        let relay = Relay::default();
        let scoped = scope();
        let id = relay.request(&Auth(true), scoped.clone(), 100).unwrap();
        let claim = relay.claim(&Auth(true), "tenant", "node", 101).unwrap().unwrap();
        relay.complete(&Auth(true), "tenant", "node", &id, claim.epoch, card.to_string(), 102).unwrap();
        relay.take(&Auth(true), "tenant", "owner", "member", &id, 103).unwrap();
        (relay, id, scoped)
    }
    let card = serde_json::json!({"kind":"approval","interactionId":"i","revision":2,"fingerprint":"f","state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["allowedOnce","rejected","skipped"],"context":{"type":"structuredQuestionnaire","intent":"question","questions":[{"id":"q","question":"Choose","options":["Yes","No"],"isMultiSelect":false,"allowsFreeText":false,"isSecret":false}]}});
    let answer = serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":[{"questionId":"q","selected":["Yes"]}]});
    let (relay, id, scoped) = permit(card.clone());
    assert!(relay.authorize_durable_answer(&Auth(true), &id, &scoped, &answer, 104).is_ok());
    assert!(relay.authorize_durable_answer(&Auth(true), &id, &scoped, &serde_json::json!({"decision":"rejected"}), 104).is_ok());
    assert!(relay.authorize_durable_answer(&Auth(true), &id, &scoped, &serde_json::json!({"decision":"skipped"}), 104).is_ok());
    assert!(relay.authorize_durable_answer(&Auth(true), &id, &scoped, &serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":[]}), 104).is_ok());
    let mut wrong = answer.clone(); wrong["questionnaireAnswers"][0]["selected"] = serde_json::json!(["wrong"]);
    assert!(matches!(relay.authorize_durable_answer(&Auth(true), &id, &scoped, &wrong, 104), Err(Error::Invalid)));
    wrong = answer.clone(); wrong["decision"] = serde_json::json!("allowedAlways");
    assert!(matches!(relay.authorize_durable_answer(&Auth(true), &id, &scoped, &wrong, 104), Err(Error::Invalid)));
    wrong = answer.clone(); let duplicate = wrong["questionnaireAnswers"][0].clone(); wrong["questionnaireAnswers"].as_array_mut().unwrap().push(duplicate);
    assert!(relay.authorize_durable_answer(&Auth(true), &id, &scoped, &wrong, 104).is_err());
    let mut foreign = scoped.clone(); foreign.channel = "other".into();
    assert!(matches!(relay.authorize_durable_answer(&Auth(true), &id, &foreign, &answer, 104), Err(Error::Denied)));
    assert!(relay.authorize_durable_answer(&Auth(true), &id, &scoped, &answer, 130).is_err());
    for secret in [Some(true), None] {
        let mut changed = card.clone();
        if let Some(secret) = secret { changed["context"]["questions"][0]["isSecret"] = serde_json::json!(secret); }
        else { changed["context"]["questions"][0].as_object_mut().unwrap().remove("isSecret"); }
        let (relay, id, scoped) = permit(changed);
        assert!(matches!(relay.authorize_durable_answer(&Auth(true), &id, &scoped, &answer, 104), Err(Error::Denied)));
    }
}

#[test]
fn durable_existing_tool_and_question_controls_use_real_permits() {
    fn allowed(scoped: Scope, card: serde_json::Value, answer: serde_json::Value) -> bool {
        let relay = Relay::default();
        let id = relay.request(&Auth(true),scoped.clone(),100).unwrap();
        let claim = relay.claim(&Auth(true),"tenant","node",101).unwrap().unwrap();
        relay.complete(&Auth(true),"tenant","node",&id,claim.epoch,card.to_string(),102).unwrap();
        relay.take(&Auth(true),"tenant","owner","member",&id,103).unwrap();
        relay.authorize_durable_answer(&Auth(true),&id,&scoped,&answer,104).is_ok()
    }
    let approval = scope();
    let card = serde_json::json!({"kind":"approval","interactionId":"i","revision":2,"fingerprint":"f","state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["rejected"],"context":{"type":"toolPermission","toolName":"tool","params":{}}});
    assert!(allowed(approval.clone(),card.clone(),serde_json::json!({"decision":"rejected"})));
    assert!(!allowed(approval,card,serde_json::json!({"decision":"rejected","questionnaireAnswers":[{"questionId":"q","text":"not-allowed"}]})));
    let mut question_scope = scope(); question_scope.kind = "question".into();
    let question = serde_json::json!({"kind":"question","interactionId":"i","revision":2,"fingerprint":"f","state":"pending","deliveryState":"pending","withdrawn":false,"context":{"type":"question","intent":"question","isBlocking":true,"questions":[{"id":"q","prompt":"What?","options":[],"secret":false,"allowFreeText":true}]}});
    assert!(allowed(question_scope,question,serde_json::json!({"outcome":"answered","answers":[{"questionId":"q","text":"synthetic"}]})));
}

    #[test]
    fn read_relay_rejects_malformed_secret_flags_before_delivery_or_permit() {
        for kind in ["approval", "question"] {
            for flag in ["secret", "isSecret"] {
                for invalid in [serde_json::json!("false"), serde_json::json!(null), serde_json::json!(1), serde_json::json!({})] {
                    let relay = Relay::default();
                    let mut scoped = scope(); scoped.kind = kind.into();
                    let id = relay.request(&Auth(true), scoped.clone(), 100).unwrap();
                    let claim = relay.claim(&Auth(true), "tenant", "node", 101).unwrap().unwrap();
                    let mut item = if kind == "approval" {
                        serde_json::json!({"id":"q","question":"Choose","options":[],"isMultiSelect":false})
                    } else {
                        serde_json::json!({"id":"q","prompt":"Choose","options":[],"allowFreeText":true})
                    };
                    item[flag] = invalid;
                    let context = if kind == "approval" {
                        serde_json::json!({"type":"structuredQuestionnaire","intent":"question","questions":[item]})
                    } else {
                        serde_json::json!({"type":"question","intent":"question","isBlocking":true,"questions":[item]})
                    };
                    let card = serde_json::json!({"kind":kind,"interactionId":"i","revision":2,"fingerprint":"f","state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["rejected"],"context":context});
                    assert_eq!(relay.complete(&Auth(true),"tenant","node",&id,claim.epoch,card.to_string(),102),Err(Error::Invalid));
                    assert_eq!(relay.take(&Auth(true),"tenant","owner","member",&id,103),Ok(None));
                    assert!(matches!(relay.authorize_durable_answer(&Auth(true),&id,&scoped,&serde_json::json!({"decision":"rejected"}),104),Err(Error::Unavailable)));
                    assert!(!relay.permits.lock().unwrap().contains_key(&id));
                }
            }
        }
    }

    #[test]
    fn read_relay_preserves_valid_secrecy_and_unknown_stays_unavailable_for_durable() {
        for secret in [Some(false), Some(true), None] {
            let relay = Relay::default();
            let scoped = scope();
            let id = relay.request(&Auth(true),scoped.clone(),100).unwrap();
            let claim = relay.claim(&Auth(true),"tenant","node",101).unwrap().unwrap();
            let mut question = serde_json::json!({"id":"q","question":"Choose","options":[],"isMultiSelect":false});
            if let Some(flag) = secret { question["isSecret"] = serde_json::json!(flag); }
            let card = serde_json::json!({"kind":"approval","interactionId":"i","revision":2,"fingerprint":"f","state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["rejected"],"context":{"type":"structuredQuestionnaire","intent":"question","questions":[question]}});
            relay.complete(&Auth(true),"tenant","node",&id,claim.epoch,card.to_string(),102).unwrap();
            let card: serde_json::Value = serde_json::from_str(&relay.take(&Auth(true),"tenant","owner","member",&id,103).unwrap().unwrap()).unwrap();
            let returned = card["context"]["questions"][0].get("isSecret");
            assert_eq!(returned.and_then(|v|v.as_bool()),secret);
            let answer = serde_json::json!({"decision":"rejected"});
            let outcome = relay.authorize_durable_answer(&Auth(true),&id,&scoped,&answer,104);
            if secret == Some(false) { assert!(outcome.is_ok()); }
            else { assert!(matches!(outcome,Err(Error::Denied))); }
        }
    }

}
