//! Device archive catalog. Session storage belongs to the project, even when
//! the transcript still names an execution worktree or a legacy workspace.

use super::CoreAgentRuntimeCompatibility;
use crate::agentic::persistence::PersistenceManager;
use crate::agentic::session::CoreSessionStorePort;
use crate::service::session::SessionStatus;
use crate::service::workspace::{WorkspaceService, WorkspaceServiceSource};
use openbitfun_runtime_ports::SessionStorePort;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Debug, Deserialize, Serialize)]
pub struct DeviceArchiveRequest {
    #[serde(default, alias = "filterWorkspaceId")]
    pub filter_workspace_id: Option<String>,
    #[serde(default)]
    pub query: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceArchive {
    workspaces: Vec<ArchiveWorkspace>,
    sessions: Vec<ArchivedSession>,
    errors: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveWorkspace {
    workspace_id: String,
    name: String,
    location: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ArchivedSession {
    workspace_id: String,
    session_id: String,
    session_name: String,
    last_active_at: u64,
}

impl CoreAgentRuntimeCompatibility {
    pub async fn list_device_archived_sessions(
        &self,
        service: &Arc<WorkspaceService>,
        request: DeviceArchiveRequest,
    ) -> Result<DeviceArchive, String> {
        archive_catalog(
            &self.persistence,
            service,
            request.filter_workspace_id.as_deref(),
            &request.query,
        )
        .await
    }
}

async fn archive_catalog(
    persistence: &PersistenceManager,
    service: &Arc<WorkspaceService>,
    filter: Option<&str>,
    query: &str,
) -> Result<DeviceArchive, String> {
    let query = query.trim().to_lowercase();
    let store = CoreSessionStorePort::new(
        persistence.path_manager().clone(),
        WorkspaceServiceSource::Provided(service.clone()),
    );
    let mut catalog = DeviceArchive {
        workspaces: Vec::new(),
        sessions: Vec::new(),
        errors: Vec::new(),
    };
    let mut projects = service.list_workspace_infos().await;
    projects.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    let mut seen = HashSet::new();
    for project in projects {
        match project.project_workspace_id() {
            Ok(id) if id != project.id => continue,
            Err(error) => {
                catalog.errors.push(error);
                continue;
            }
            _ => {}
        }
        let path = match store.resolve_workspace_storage(&project.id).await {
            Ok(resolution) => resolution.effective_storage_path,
            Err(error) => {
                catalog.errors.push(format!("{}: {error}", project.name));
                continue;
            }
        };
        if !seen.insert(path.clone()) {
            continue;
        }
        let root = project.root_path.to_string_lossy();
        let location = match project
            .metadata
            .get("sshHost")
            .and_then(|host| host.as_str())
        {
            Some(host) if project.remote_ssh_connection_id().is_some() => {
                format!("{host} · {root}")
            }
            _ => root.into_owned(),
        };
        catalog.workspaces.push(ArchiveWorkspace {
            workspace_id: project.id.clone(),
            name: project.name.clone(),
            location,
        });
        if filter.is_some_and(|id| id != project.id) {
            continue;
        }
        // Read persisted metadata (including deferred imports) without launching
        // external discovery for every project on the device.
        let matches_project = query.is_empty() || project.name.to_lowercase().contains(&query);
        match persistence.list_session_metadata(&path).await {
            Ok(records) => catalog.sessions.extend(
                records
                    .into_iter()
                    .filter(|row| row.status == SessionStatus::Archived)
                    .filter(|row| {
                        matches_project
                            || row.session_name.to_lowercase().contains(&query)
                            || row.session_id.to_lowercase().contains(&query)
                    })
                    .map(|row| ArchivedSession {
                        workspace_id: project.id.clone(),
                        session_id: row.session_id,
                        session_name: row.session_name,
                        last_active_at: row.last_active_at,
                    }),
            ),
            Err(error) => catalog.errors.push(format!("{}: {error}", project.name)),
        }
    }
    if let Some(id) = filter {
        if !catalog.workspaces.iter().any(|row| row.workspace_id == id) {
            return Err(format!("Archive workspace unavailable: {id}"));
        }
    }
    catalog
        .sessions
        .sort_by_key(|row| std::cmp::Reverse(row.last_active_at));
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::session::SessionMetadata;

    #[tokio::test]
    async fn lists_unopened_projects_and_routes_duplicate_ids_by_storage_owner() {
        let temp = tempfile::tempdir().unwrap();
        let service =
            Arc::new(WorkspaceService::new_isolated_for_tests(temp.path().join("user")).await);
        let persistence = PersistenceManager::new(service.path_manager().clone()).unwrap();
        let mut owners = Vec::new();
        for (name, time) in [("first", 10), ("second", 20)] {
            let root = temp.path().join(name);
            std::fs::create_dir_all(&root).unwrap();
            let project = service
                .register_local_workspace_record(root.clone())
                .await
                .unwrap();
            owners.push(project.id);
            let mut row = SessionMetadata::new(
                "same".into(),
                "Title".into(),
                "agent".into(),
                "model".into(),
            );
            row.workspace_id = Some("old-worktree".into());
            row.last_active_at = time;
            row.status = SessionStatus::Archived;
            persistence
                .save_session_metadata(&root, &row)
                .await
                .unwrap();
            row.session_id = "active".into();
            row.status = SessionStatus::Active;
            persistence
                .save_session_metadata(&root, &row)
                .await
                .unwrap();
        }
        assert!(service.get_current_workspace().await.is_none());
        let all = archive_catalog(&persistence, &service, None, "")
            .await
            .unwrap();
        assert!(all.errors.is_empty(), "{:?}", all.errors);
        assert_eq!(all.workspaces.len(), 2);
        assert_eq!(all.sessions.len(), 2);
        assert_eq!(all.sessions[0].workspace_id, owners[1]);
        assert_eq!(all.sessions[1].workspace_id, owners[0]);
        let one = archive_catalog(&persistence, &service, Some(&owners[0]), " TiTLe ")
            .await
            .unwrap();
        assert_eq!(one.workspaces.len(), 2);
        assert_eq!(one.sessions.len(), 1);
        assert_eq!(one.sessions[0].workspace_id, owners[0]);
        let named = archive_catalog(&persistence, &service, None, "SECOND")
            .await
            .unwrap();
        assert_eq!(named.sessions.len(), 1);
        assert_eq!(named.sessions[0].workspace_id, owners[1]);
        assert!(
            archive_catalog(&persistence, &service, Some(&owners[0]), "second")
                .await
                .unwrap()
                .sessions
                .is_empty()
        );
        assert!(archive_catalog(&persistence, &service, Some("gone"), "")
            .await
            .is_err());
    }
}
