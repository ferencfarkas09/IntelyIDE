//! Commands of Settings > Claude accounts (`intely_agent_host::accounts`). Signing in happens in a terminal tab (`term_open` with `signIn`),
//! where the claude CLI talks to the person itself; nothing here sees a login.

use intely_agent_host::{Account, AccountStatus};
use intely_core::EngineError;
use tauri::State;

use crate::agents::AgentSlot;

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
