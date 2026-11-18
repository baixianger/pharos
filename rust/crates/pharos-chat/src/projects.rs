//! Reuse the existing Project registry; locations never grant execution access.
use crate::{ChatError, ConversationRef, SqliteChatStore};
use pharos_api::{ProjectLocation, ProjectSummary};
use rusqlite::{Connection, params};
use uuid::Uuid;
impl SqliteChatStore {
    /// The caller obtained this host/path from an authoritative Session service.
    /// No filesystem canonicalization or repository discovery is performed here.
    pub(crate) fn associate_session_project_in_conn(
        conn: &Connection,
        scope: &ConversationRef,
        location: Option<&ProjectLocation>,
    ) -> Result<Option<String>, ChatError> {
        let Some(location) = location else {
            return Ok(None);
        };
        if location.host_id.trim().is_empty()
            || location.path.trim().is_empty()
            || !std::path::Path::new(&location.path).is_absolute()
            || location.path.contains('\0')
        {
            return Ok(None);
        }
        let ids:Vec<String>=conn.prepare("SELECT project_id FROM project_checkouts WHERE host_device_id=?1 AND checkout_path=?2 ORDER BY project_id")?.query_map(params![location.host_id,location.path],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
        if ids.len() > 1 {
            return Err(ChatError::Conflict(
                "multiple Projects claim this host/path; resolve the existing registry mappings"
                    .into(),
            ));
        }
        let project = if let Some(id) = ids.first() {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE project_id=?1)",
                [id],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(ChatError::Conflict(
                    "Project location has a missing registry record".into(),
                ));
            }
            id.clone()
        } else {
            let id = Uuid::new_v4().to_string();
            let name = std::path::Path::new(&location.path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&location.path);
            conn.execute("INSERT INTO projects(project_id,name,project_path,meta_json) VALUES(?1,?2,?3,'{}')",params![id,name,location.path])?;
            conn.execute("INSERT INTO project_checkouts(host_device_id,project_id,checkout_path) VALUES(?1,?2,?3)",params![location.host_id,id,location.path])?;
            id
        };
        if let Some(thread) = scope.thread_id() {
            // Preserve the associations the child inherited before its first
            // child-specific link. This remains an additive resource operation.
            let has_explicit: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_projects WHERE channel_id=?1 AND thread_id=?2)",
                params![scope.channel_id(), thread],
                |r| r.get(0),
            )?;
            if !has_explicit {
                conn.execute("INSERT OR IGNORE INTO thread_projects(channel_id,thread_id,project_id) SELECT ?1,?2,project_id FROM channel_projects WHERE channel_id=?1",params![scope.channel_id(),thread])?;
            }
            conn.execute(
                "INSERT OR IGNORE INTO thread_projects VALUES(?1,?2,?3)",
                params![scope.channel_id(), thread, project],
            )?;
        } else {
            conn.execute(
                "INSERT OR IGNORE INTO channel_projects VALUES(?1,?2)",
                params![scope.channel_id(), project],
            )?;
        }
        Ok(Some(project))
    }
    pub fn registered_projects(&self) -> Result<Vec<ProjectSummary>, ChatError> {
        let conn = self.lock()?;
        let rows: Vec<(String, String, String, String)> = conn
            .prepare(
                "SELECT project_id,name,project_path,meta_json FROM projects ORDER BY project_id",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|(id,name,path,meta)|{
            let locations:Vec<ProjectLocation>=conn.prepare("SELECT host_device_id,checkout_path FROM project_checkouts WHERE project_id=?1 ORDER BY host_device_id")?.query_map([&id],|r|Ok(ProjectLocation{host_id:r.get(0)?,path:r.get(1)?}))?.collect::<rusqlite::Result<_>>()?;
            let meta:serde_json::Value=serde_json::from_str(&meta)?;
            Ok(ProjectSummary{project_id:Some(id),project_path:path,name,tracked_devices:locations.iter().map(|l|l.host_id.clone()).collect(),active_sessions_count:0,related_session_ids:None,locations,repository_url:meta.get("repositoryUrl").and_then(|v|v.as_str()).map(str::to_owned)})
        }).collect()
    }
}
