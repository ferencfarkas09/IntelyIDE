//! Tauri glue of the Claude Agent SDK setup (`intely_agent_host::sdk_setup`): the check after an update of the app, the plan the person
//! confirms and the install. Listed in `generate_handler!` under the "agent sdk commands" marker in `lib.rs`.
//!
//! Nothing here runs at startup by itself: the window asks for the check (once per version of the app, and when Settings > AI looks for the
//! providers), and the install needs the id of the plan the person saw.

use std::sync::Mutex;

use intely_agent_host::sdk_setup::{SdkCheck, SdkInstallPlan, SdkSetup};
use intely_core::EngineError;
use intely_settings::types::ProviderInfo;
use tauri::{AppHandle, Emitter, State};

use crate::agents::{process_basics, sidecar_js};
use crate::commands::EngineSlot;

type Res<T> = Result<T, EngineError>;

/// The last answer of the check, for the provider list that is read without looking again.
static LAST: Mutex<Option<SdkCheck>> = Mutex::new(None);

fn remember(c: &SdkCheck) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(c.clone());
}

fn setup(engine: &EngineSlot) -> Res<SdkSetup> {
    let mut env = process_basics();
    if let Ok(e) = engine.get() {
        env.extend(e.login_env());
    }
    SdkSetup::new(
        std::env::var_os("INTELY_NODE").map(Into::into),
        sidecar_js(),
        &env,
    )
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| EngineError::new("io", e.to_string()))?
}

/// Puts what is known about the SDK into Claude's entry, in the form its card reads (`message: "sdk_unverified: ..."`). A message of the
/// detection itself (no CLI, an old one) comes first.
pub fn annotate(list: &mut [ProviderInfo]) {
    let message = LAST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(SdkCheck::message);
    for p in list
        .iter_mut()
        .filter(|p| p.id == "claude" && p.message.is_none())
    {
        p.message.clone_from(&message);
    }
}

/// Looks again, and is quiet about a check that could not be made (no Node, no sidecar): the run itself says that in full.
/// Started next to the detection of the programs; wait for it before [`annotate`].
pub fn refresh(engine: &EngineSlot) -> Option<tauri::async_runtime::JoinHandle<()>> {
    let s = setup(engine).ok()?;
    Some(tauri::async_runtime::spawn_blocking(move || {
        let _ = s.check().inspect(remember);
    }))
}

#[tauri::command]
pub async fn sdk_check(engine: State<'_, EngineSlot>) -> Res<SdkCheck> {
    let s = setup(&engine)?;
    blocking(move || s.check().inspect(remember)).await
}

#[tauri::command]
pub async fn sdk_install_plan(engine: State<'_, EngineSlot>) -> Res<SdkInstallPlan> {
    let s = setup(&engine)?;
    blocking(move || s.plan()).await
}

/// Downloads and installs the pinned SDK after the person confirmed the plan `plan_id`. Progress goes out as `sdk:progress`.
#[tauri::command]
pub async fn sdk_install(
    app: AppHandle,
    engine: State<'_, EngineSlot>,
    plan_id: String,
) -> Res<SdkCheck> {
    let s = setup(&engine)?;
    blocking(move || {
        s.install(&plan_id, |p| {
            let _ = app.emit("sdk:progress", p);
        })?;
        // the sidecar's own word, not the installer's
        s.check().inspect(remember)
    })
    .await
}
