//! Commands of Settings > Claude accounts (`intely_agent_host::accounts`). Signing in happens in a terminal tab (`term_open` with `signIn`),
//! where the claude CLI talks to the person itself; nothing here sees a login.

use std::collections::BTreeMap;

use intely_agent_host::{Account, AccountStatus, AccountStore, Project};
use intely_core::EngineError;
use serde::Serialize;
use tauri::{AppHandle, State};

use super::switchhook::active_workspace_id;
use crate::agents::{repos, AgentSlot};
use crate::commands::EngineSlot;

type Res<T> = Result<T, EngineError>;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| EngineError::new("io", e.to_string()))?
}

#[tauri::command]
pub async fn accounts_list(agents: State<'_, AgentSlot>) -> Res<Vec<Account>> {
    let store = agents.host().accounts();
    blocking(move || store.list()).await
}

#[tauri::command]
pub async fn accounts_create(agents: State<'_, AgentSlot>, name: String, color: Option<String>) -> Res<Account> {
    let store = agents.host().accounts();
    blocking(move || store.create(&name, color.as_deref())).await
}

#[tauri::command]
pub async fn accounts_update(agents: State<'_, AgentSlot>, id: String, name: String, color: Option<String>) -> Res<Account> {
    let store = agents.host().accounts();
    blocking(move || store.update(&id, &name, color.as_deref())).await
}

/// Whether the CLI is signed in to an account; without an id, to the login it has on this computer.
#[tauri::command]
pub async fn accounts_status(agents: State<'_, AgentSlot>, id: Option<String>) -> Res<AccountStatus> {
    let host = agents.host().clone();
    blocking(move || host.account_status(id.as_deref())).await
}

/// Signs the account out and deletes its folder; the window asked the person first.
#[tauri::command]
pub async fn accounts_remove(agents: State<'_, AgentSlot>, id: String) -> Res<()> {
    let host = agents.host().clone();
    blocking(move || host.account_remove(&id)).await
}

/// Which accounts the open workspace and its repositories have, by repository id (the window knows no folders). See `accounts::Projects`.
#[derive(Serialize)]
pub struct OpenProjects {
    workspace: Option<String>,
    repos: BTreeMap<String, String>,
}

async fn open_projects(app: &AppHandle, engine: &EngineSlot, store: AccountStore) -> Res<OpenProjects> {
    let (workspace, open) = (active_workspace_id(app), repos(engine).await?);
    blocking(move || {
        let all = store.projects()?;
        let repos = open.into_iter().filter_map(|r| all.repos.get(r.path.to_string_lossy().as_ref()).map(|a| (r.id, a.clone()))).collect();
        Ok(OpenProjects { workspace: workspace.and_then(|w| all.workspaces.get(&w).cloned()), repos })
    })
    .await
}

#[tauri::command]
pub async fn accounts_projects(app: AppHandle, engine: State<'_, EngineSlot>, agents: State<'_, AgentSlot>) -> Res<OpenProjects> {
    open_projects(&app, &engine, agents.host().accounts()).await
}

/// Gives a repository of the open workspace, or without `repo_id` the workspace itself, an account; without `account` it has none of its own.
#[tauri::command]
pub async fn accounts_assign(app: AppHandle, engine: State<'_, EngineSlot>, agents: State<'_, AgentSlot>, repo_id: Option<String>, account: Option<String>) -> Res<OpenProjects> {
    let store = agents.host().accounts();
    let writer = store.clone();
    match repo_id {
        Some(id) => {
            let repo = repos(&engine).await?.into_iter().find(|r| r.id == id).ok_or_else(|| EngineError::new("unknownRepo", format!("unknown repository {id}")))?;
            blocking(move || writer.assign(Project::Repo(&repo.path), account.as_deref())).await?;
        }
        None => {
            let id = active_workspace_id(&app).ok_or_else(|| EngineError::new("noWorkspace", "no workspace is open"))?;
            blocking(move || writer.assign(Project::Workspace(&id), account.as_deref())).await?;
        }
    }
    open_projects(&app, &engine, store).await
}
