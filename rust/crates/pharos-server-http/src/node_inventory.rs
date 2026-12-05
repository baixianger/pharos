//! Owner-only small reads over the last committed Node inventory. Transport
//! pages remain an ingestion detail; callers page after filtering and sorting.
use super::*;
use pharos_api::SessionSummary;
use serde::Deserialize;
use sha2::{Digest, Sha256};

type Position = (usize, usize);

#[derive(Debug, Clone)]
pub(super) struct InventoryIndex {
    recent: Vec<Position>,
    by_id: HashMap<String, Position>,
}

impl InventoryIndex {
    pub(super) fn new(pages: &[InventoryPage]) -> Result<Self, ()> {
        let mut recent = Vec::new();
        let mut by_id = HashMap::new();
        for (page, value) in pages.iter().enumerate() {
            for (row, session) in value.inventory.sessions.iter().enumerate() {
                if session.session_id.is_empty()
                    || by_id
                        .insert(session.session_id.clone(), (page, row))
                        .is_some()
                {
                    return Err(());
                }
                recent.push((page, row));
            }
        }
        // Parse once on publication, never once per browser status/row read.
        let timestamps: HashMap<_, _> = recent
            .iter()
            .map(|&position| {
                let value = &pages[position.0].inventory.sessions[position.1];
                let stamp = time::OffsetDateTime::parse(
                    &value.updated_at,
                    &time::format_description::well_known::Rfc3339,
                )
                .map(|t| t.unix_timestamp_nanos())
                .unwrap_or(i128::MIN);
                (position, stamp)
            })
            .collect();
        recent.sort_unstable_by(|a, b| {
            timestamps[b].cmp(&timestamps[a]).then_with(|| {
                pages[a.0].inventory.sessions[a.1]
                    .session_id
                    .cmp(&pages[b.0].inventory.sessions[b.1].session_id)
            })
        });
        Ok(Self { recent, by_id })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct InventoryQuery {
    pub(super) cursor: Option<String>,
    archived: Option<String>,
    limit: Option<usize>,
    workspace_path: Option<String>,
}

impl InventoryQuery {
    pub(super) fn validate(&self) -> Result<(), E> {
        if !matches!(
            self.archived.as_deref().unwrap_or("include"),
            "hide" | "include" | "only"
        ) || !(1..=200).contains(&self.limit.unwrap_or(100))
            || self
                .workspace_path
                .as_ref()
                .is_some_and(|p| p.is_empty() || p.len() > 4096 || p.chars().any(char::is_control))
            || (self.paginated() && self.cursor.as_ref().is_some_and(|c| c.len() > 256))
        {
            return Err(E::Invalid);
        }
        Ok(())
    }

    fn paginated(&self) -> bool {
        self.archived.is_some()
            || self.limit.is_some()
            || self.workspace_path.is_some()
            || self.cursor.as_deref().is_some_and(|c| c.starts_with("q1."))
    }

    fn fingerprint(&self, tenant: &str, node: &str) -> String {
        // Binding, not a credential: every read still checks the live owner.
        let scope = serde_json::to_vec(&(
            tenant,
            node,
            self.archived.as_deref().unwrap_or("include"),
            self.limit.unwrap_or(100),
            self.workspace_path.as_deref(),
        ))
        .expect("serialize inventory query");
        format!("{:x}", Sha256::digest(scope))
    }

    fn matches(&self, session: &SessionSummary) -> bool {
        let archive = match self.archived.as_deref().unwrap_or("include") {
            "hide" => !session.archived,
            "only" => session.archived,
            _ => true,
        };
        archive
            && self.workspace_path.as_deref().is_none_or(|root| {
                let root = root.trim_end_matches(['/', '\\']);
                session.workspace_path == root
                    || session
                        .workspace_path
                        .strip_prefix(root)
                        .is_some_and(|suffix| suffix.starts_with(['/', '\\']))
            })
    }
}

fn response(
    record: &MachineInventoryRecord,
    page: &InventoryPage,
    online: bool,
    sessions: Vec<SessionSummary>,
) -> serde_json::Value {
    let inventory = MachineSessionsResponse {
        machine_id: page.inventory.machine_id.clone(),
        observation: page.inventory.observation.clone(),
        inventory_stale: page.inventory.inventory_stale,
        stale_providers: page.inventory.stale_providers.clone(),
        total_sessions: page.inventory.total_sessions,
        sessions,
    };
    let mut value = serde_json::to_value(inventory).expect("serialize inventory");
    let now = NodeStreamHub::now_ms();
    value["transportStale"] = json!(
        !online
            || now.saturating_sub(record.received_at_ms.min(record.observed_at_ms),)
                >= MACHINE_MIRROR_STALE.as_millis() as i64
    );
    value["transportTruncated"] = json!(page.inventory.total_sessions.is_some());
    value["snapshotRows"] = json!(record.rows);
    value["snapshotId"] = json!(record.snapshot_id.to_string());
    value["nextCursor"] = serde_json::Value::Null;
    if let Some(complete) = page.source_complete {
        value["sourceComplete"] = json!(complete);
    }
    if let Some(as_of) = &page.as_of {
        value["asOf"] = json!(as_of);
    }
    value
}

impl NodeStreamHub {
    pub(super) fn read_inventory(
        &self,
        binding: &NodeBinding,
        query: &InventoryQuery,
    ) -> Result<Option<serde_json::Value>, E> {
        query.validate()?;
        let tenant = binding.tenant.as_str();
        let node = binding.node_id.as_str();
        // Existing clients without the new filters keep their transport cursor.
        if !query.paginated() {
            return self.get_inventory_page_for(tenant, node, query.cursor.as_deref(), Some(binding));
        }
        let scope = query.fingerprint(tenant, node);
        let g = self.inner.lock().map_err(|_| E::Unavailable)?;
        let key = (tenant.to_owned(), node.to_owned());
        if g.mirror_bindings.get(&key) != Some(&(binding.principal.clone(), binding.membership_id.clone())) {
            return if query.cursor.is_some() { Err(E::InventoryExpired) } else { Ok(None) };
        }
        let (record, offset) = if let Some(cursor) = &query.cursor {
            let parts: Vec<_> = cursor.split('.').collect();
            if parts.len() != 4 || parts[0] != "q1" || parts[3] != scope {
                return Err(E::InventoryExpired);
            }
            let id: u64 = parts[1].parse().map_err(|_| E::Invalid)?;
            let offset: usize = parts[2].parse().map_err(|_| E::Invalid)?;
            let record = g
                .machine_inventory
                .get(&key)
                .into_iter()
                .chain(g.previous_inventory.get(&key))
                .find(|r| r.snapshot_id == id)
                .ok_or(E::InventoryExpired)?;
            if offset == 0 || offset >= record.index.recent.len() {
                return Err(E::InventoryExpired);
            }
            (record, offset)
        } else {
            let Some(record) = g.machine_inventory.get(&key) else {
                return Ok(None);
            };
            (record, 0)
        };
        let record = Arc::clone(record);
        let online = g.online.contains(&key);
        drop(g);
        let header = record.pages.first().ok_or(E::Unavailable)?;
        let mut value = response(&record, header, online, vec![]);
        let mut bytes = serde_json::to_vec(&value)
            .map_err(|_| E::Unavailable)?
            .len()
            + 256;
        let mut rows = Vec::new();
        let mut next = None;
        for (index, &(page, row)) in record.index.recent.iter().enumerate().skip(offset) {
            let session = &record.pages[page].inventory.sessions[row];
            if !query.matches(session) {
                continue;
            }
            let size = serde_json::to_vec(session)
                .map_err(|_| E::Unavailable)?
                .len()
                + 1;
            if rows.len() == query.limit.unwrap_or(100)
                || bytes + size > MACHINE_INVENTORY_MAX_BYTES
            {
                if rows.is_empty() {
                    return Err(E::Unavailable);
                }
                next = Some(format!("q1.{}.{}.{}", record.snapshot_id, index, scope));
                break;
            }
            bytes += size;
            rows.push(session.clone());
        }
        value["sessions"] = serde_json::to_value(rows).map_err(|_| E::Unavailable)?;
        value["nextCursor"] = json!(next);
        Ok(Some(value))
    }

    pub(super) fn inventory_session(
        &self, binding: &NodeBinding, session: &str,
    ) -> Result<Option<serde_json::Value>, E> {
        let g = self.inner.lock().map_err(|_| E::Unavailable)?;
        let key = (binding.tenant.clone(), binding.node_id.clone());
        if g.mirror_bindings.get(&key) != Some(&(binding.principal.clone(), binding.membership_id.clone())) {
            return Ok(None);
        }
        let Some(record) = g.machine_inventory.get(&key) else { return Ok(None); };
        let Some(&(page, row)) = record.index.by_id.get(session) else { return Ok(None); };
        let record = Arc::clone(record);
        let online = g.online.contains(&key);
        drop(g);
        let header = &record.pages[page];
        Ok(Some(response(&record, header, online, vec![header.inventory.sessions[row].clone()])))
    }

}

/// One mirrored metadata row, without polling every Session or reading history.
pub(super) async fn get_session<S, A>(
    State(state): State<Arc<StreamState<S, A>>>,
    Path((tenant, node, session)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response
where
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
{
    let principal = match user_principal(&state, &headers, &tenant).await {
        Ok(value) => value,
        Err(e) => return error(e),
    };
    if !origin_allowed(&headers, &state.origins) {
        return error(E::Forbidden);
    }
    let binding = match require_node_owner(&state, &tenant, &node, &principal).await {
        Ok(value) => value,
        Err(e) => return error(e),
    };
    match state.hub.inventory_session(&binding, &session) {
        Ok(Some(value)) => success(value),
        Ok(None) => error(E::NotFound),
        Err(e) => error(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bound_hub() -> (NodeStreamHub, NodeBinding) {
        let hub = NodeStreamHub::new();
        let binding = NodeBinding { tenant: "t".into(), node_id: "n".into(), local_node_id: "local".into(), principal: "owner".into(), membership_id: "member".into() };
        hub.bind_mirror(&binding);
        (hub, binding)
    }

    fn row(id: &str, path: &str, time: &str, archived: bool, title: &str) -> serde_json::Value {
        json!({"sessionId":id,"machineId":"local","agentType":"codex","workspacePath":path,
            "title":title,"status":"idle","updatedAt":time,"avatarSeed":id,"archived":archived})
    }

    fn page(rows: Vec<serde_json::Value>, total: Option<usize>) -> serde_json::Value {
        let mut v = json!({"machineId":"local","inventoryStale":true,"sourceComplete":false,
            "observation":{"status":"partial","source":"owner"},"sessions":rows});
        if let Some(total) = total { v["totalSessions"] = json!(total); }
        v
    }

    fn query(value: serde_json::Value) -> InventoryQuery { serde_json::from_value(value).unwrap() }

    #[test]
    fn filtered_pages_sort_globally_and_keep_quality_across_snapshot_rollover() {
        let (hub, binding) = bound_hub();
        let now = NodeStreamHub::now_ms();
        let first = page(vec![row("excluded", "/project-other", "2026-03-01T00:00:00Z", false, "x"),
            row("z", "/project/sub", "2026-01-01T00:00:00Z", false, "z")], Some(5));
        let second = page(vec![row("a", "/project", "2026-01-01T01:00:00+01:00", false, "a"),
            row("archive", "/project", "2026-02-01T00:00:00Z", true, "archive")], Some(5));
        hub.stage_inventory_page("t", "n", now, 0, false, first).unwrap();
        hub.stage_inventory_page("t", "n", now, 1, true, second).unwrap();
        let q = query(json!({"archived":"hide","limit":1,"workspacePath":"/project"}));
        let a = hub.read_inventory(&binding, &q).unwrap().unwrap();
        assert_eq!(a["sessions"][0]["sessionId"], "a");
        assert_eq!(a["sessions"].as_array().unwrap().len(), 1);
        // Existing transport cursors keep their original numeric parser, even
        // when their spelling has more leading zeroes than a new query cursor.
        let legacy = format!("{}{}.1", "0".repeat(300), a["snapshotId"].as_str().unwrap());
        let legacy_page = hub.read_inventory(&binding, &query(json!({"cursor":legacy}))).unwrap().unwrap();
        assert_eq!(legacy_page["sessions"][0]["sessionId"], "a");
        let cursor = a["nextCursor"].as_str().unwrap().to_string();
        hub.upsert_machine_inventory("t", "n", now + 1, page(vec![row("new", "/project", "2026-04-01T00:00:00Z", false, "new")], None)).unwrap();
        let continuation = query(json!({"archived":"hide","limit":1,"workspacePath":"/project","cursor":cursor}));
        let z = hub.read_inventory(&binding, &continuation).unwrap().unwrap();
        assert_eq!(z["sessions"][0]["sessionId"], "z");
        assert!(z["nextCursor"].is_null());
        assert_eq!(z["sourceComplete"], false);
        assert_eq!(z["transportTruncated"], true);
        assert_eq!(z["inventoryStale"], true);
        assert_eq!(z["transportStale"], true); // no online Node was asserted
        assert_eq!(z["observation"]["status"], "partial");
        hub.upsert_machine_inventory("t", "n", now + 2, page(vec![row("newest", "/project", "2026-05-01T00:00:00Z", false, "newest")], None)).unwrap();
        assert!(matches!(hub.read_inventory(&binding, &continuation), Err(E::InventoryExpired)));
    }

    #[test]
    fn byte_budget_pages_without_losing_rows_and_rejects_one_oversized_response() {
        let (hub, binding) = bound_hub();
        let now = NodeStreamHub::now_ms();
        let large = "x".repeat(300_000);
        hub.stage_inventory_page("t", "n", now, 0, false, page(vec![row("a", "/p", "2026-01-01T00:00:00Z", false, &large)], None)).unwrap();
        hub.stage_inventory_page("t", "n", now, 1, true, page(vec![row("b", "/p", "2026-01-01T00:00:00Z", false, &large)], None)).unwrap();
        let first = hub.read_inventory(&binding, &query(json!({"limit":200}))).unwrap().unwrap();
        assert!(serde_json::to_vec(&first).unwrap().len() <= MACHINE_INVENTORY_MAX_BYTES);
        assert_eq!(first["sessions"][0]["sessionId"], "a");
        let next = hub.read_inventory(&binding, &query(json!({"limit":200,"cursor":first["nextCursor"]}))).unwrap().unwrap();
        assert!(serde_json::to_vec(&next).unwrap().len() <= MACHINE_INVENTORY_MAX_BYTES);
        assert_eq!(next["sessions"][0]["sessionId"], "b");
        assert!(next["nextCursor"].is_null());

        // The source report fits the transport, while the result envelope and
        // safety margin cannot fit its only row. It must not report empty success.
        let mut oversized = page(vec![row("huge", "/p", "2026-01-01T00:00:00Z", false, "")], None);
        let base = serde_json::to_vec(&oversized).unwrap().len();
        oversized["sessions"][0]["title"] = json!("x".repeat(MACHINE_INVENTORY_MAX_BYTES - base - 1));
        assert!(serde_json::to_vec(&oversized).unwrap().len() <= MACHINE_INVENTORY_MAX_BYTES);
        hub.upsert_machine_inventory("t", "n", now + 1, oversized).unwrap();
        assert!(matches!(hub.read_inventory(&binding, &query(json!({"limit":1}))), Err(E::Unavailable)));
    }

    #[test]
    fn rejects_invalid_bounds_and_changed_cursor_scope() {
        let (hub, binding) = bound_hub();
        let report = page(vec![row("a", "/p", "2026-01-01T00:00:00Z", false, "a"), row("b", "/p", "2026-01-01T00:00:00Z", false, "b")], None);
        hub.upsert_machine_inventory("t", "n", NodeStreamHub::now_ms(), report).unwrap();
        for q in [json!({"limit":0}), json!({"limit":201}), json!({"workspacePath":""}), json!({"workspacePath":"/p\n"}), json!({"cursor":"x".repeat(257)}), json!({"limit":1,"cursor":"q1.".repeat(100)})] {
            assert!(matches!(hub.read_inventory(&binding, &query(q)), Err(E::Invalid)));
        }
        let a = hub.read_inventory(&binding, &query(json!({"limit":1,"archived":"hide"}))).unwrap().unwrap();
        let changed = query(json!({"limit":1,"archived":"only","cursor":a["nextCursor"]}));
        assert!(matches!(hub.read_inventory(&binding, &changed), Err(E::InventoryExpired)));
        assert!(matches!(hub.read_inventory(&binding, &query(json!({"limit":1,"cursor":"q1.bad"}))), Err(E::InventoryExpired)));
    }
}
