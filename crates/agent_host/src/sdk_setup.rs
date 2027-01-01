//! The pinned Claude Agent SDK, checked and installed from the window ("Install it now") instead of by two commands in a terminal.
//!
//! An update of the app can move the pin (another version, or one file of a dependency): the folder installed for the last version is then
//! refused by the sidecar (`sdk_unverified`) and no Claude run starts. Nothing here decides what is a good SDK or downloads anything by
//! itself: the check is the sidecar's own (`index.js --probe`: location, owner, every file against the shipped list) and the install is the
//! installer that ships in the app (`sdk-install.js`: registry.npmjs.org only, every hash and the whole tree checked, no package script run).
//!
//! * Confirm first: [`SdkSetup::install`] takes the id of the plan the person saw and refuses when the plan is another one by then.
//! * The child gets a short allow-list of variables. `NODE_OPTIONS`, `NODE_PATH` and `npm_config_*` never reach it (the installer refuses to
//!   work with them, and a login shell that exports one made the terminal command fail).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use intely_core::sys::{kill_group, NewGroup, Pid};
use intely_core::EngineError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Hashing some thousand files on a slow disk; the sidecar itself gives up after 40 s.
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const PLAN_TIMEOUT: Duration = Duration::from_secs(30);
/// The installer ends by itself after 5 minutes; this is for one that hangs.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(6 * 60);
const MAX_LINE: usize = 512 * 1024;

/// The variables the child may see (names compared without case on Windows).
const ENV_ALLOWED: &[&str] = &[
    "HOME",
    "PATH",
    "USER",
    "LANG",
    "TMPDIR",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "SystemRoot",
    "SystemDrive",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
];

/// What the sidecar says about the installed SDK.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdkCheck {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// `sdk_missing`, `sdk_incompatible`, `sdk_unverified` or `sdk_broken`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl SdkCheck {
    /// The form the provider card reads from `ProviderInfo.message`: `sdk_unverified: <detail>`; `None` when the SDK is fine.
    pub fn message(&self) -> Option<String> {
        let code = self.code.as_deref().filter(|_| !self.ok)?;
        Some(format!(
            "{code}: {}",
            self.detail.as_deref().unwrap_or_default()
        ))
    }
}

/// What an install would do, shown before anything is downloaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdkInstallPlan {
    pub plan_id: String,
    pub version: String,
    pub packages: u32,
    pub files: u32,
    pub hosts: Vec<String>,
    /// The folder, with the home shown as `~`.
    pub dir: String,
}

/// One step of a running install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdkProgress {
    /// `download`, `verify` or `install`.
    pub phase: String,
    pub done: u32,
    pub total: u32,
}

/// Node, the app's sidecar and the login environment.
pub struct SdkSetup {
    node: PathBuf,
    index_js: PathBuf,
    env: HashMap<String, String>,
}

fn err(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::new(code, message.into())
}

fn short(s: &str) -> String {
    s.trim().chars().take(400).collect()
}

fn count(v: &Value) -> u32 {
    v.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0)
}

impl SdkSetup {
    /// `env` is the login environment; only the allow-list of it reaches the child.
    pub fn new(
        node: Option<PathBuf>,
        index_js: PathBuf,
        env: &HashMap<String, String>,
    ) -> Result<Self, EngineError> {
        let node = node.or_else(|| crate::config::find_on_path("node", env)).ok_or_else(|| err("nodeNotFound", "Node.js was not found on the login shell's PATH; the Claude Agent SDK needs Node 24 or newer"))?;
        if !index_js.is_file() {
            return Err(err(
                "sidecarMissing",
                format!(
                    "the agent sidecar bundle is missing: {}",
                    index_js.display()
                ),
            ));
        }
        let allowed = |k: &str| {
            k.starts_with("LC_")
                || ENV_ALLOWED.iter().any(|a| {
                    if cfg!(windows) {
                        a.eq_ignore_ascii_case(k)
                    } else {
                        *a == k
                    }
                })
        };
        Ok(Self {
            node,
            index_js,
            env: env
                .iter()
                .filter(|(k, _)| allowed(k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        })
    }

    fn installer(&self) -> PathBuf {
        self.index_js.with_file_name("sdk-install.js")
    }

    /// Runs `node <script> <args>` and hands every JSON line of its output to `line`. `Ok(false)` = it ended with an error status.
    fn run(
        &self,
        script: &Path,
        args: &[&str],
        limit: Duration,
        mut line: impl FnMut(Value),
    ) -> Result<bool, EngineError> {
        let mut cmd = Command::new(&self.node);
        cmd.arg(script)
            .args(args)
            .env_clear()
            .envs(&self.env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .new_group();
        if let Some(dir) = script.parent() {
            cmd.current_dir(dir);
        }
        let mut child = cmd.spawn().map_err(|e| {
            err(
                "sdkSetupFailed",
                format!("{} could not be started: {e}", self.node.display()),
            )
        })?;
        let pid = child.id();
        let out = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(out);
            loop {
                let mut buf = Vec::new();
                match reader
                    .by_ref()
                    .take(MAX_LINE as u64)
                    .read_until(b'\n', &mut buf)
                {
                    Ok(n) if n > 0 => {
                        if tx.send(buf).is_err() {
                            return;
                        }
                    }
                    _ => return,
                }
            }
        });
        let deadline = Instant::now() + limit;
        loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(buf) => {
                    if let Ok(v) = serde_json::from_slice::<Value>(&buf) {
                        line(v);
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    kill_group(pid as Pid, true);
                    let _ = child.wait();
                    return Err(err(
                        "sdkSetupTimeout",
                        format!("no answer within {} s", limit.as_secs()),
                    ));
                }
            }
        }
        // its output is closed; a child that stays alive after that does not get more time either
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Ok(status.success()),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                Ok(None) => {
                    kill_group(pid as Pid, true);
                    let _ = child.wait();
                    return Err(err("sdkSetupTimeout", format!("no answer within {} s", limit.as_secs())));
                }
                Err(e) => return Err(err("sdkSetupFailed", e.to_string())),
            }
        }
    }

    /// The sidecar's own check of the installed SDK. Downloads and changes nothing.
    pub fn check(&self) -> Result<SdkCheck, EngineError> {
        let mut found = None;
        self.run(&self.index_js, &["--probe"], CHECK_TIMEOUT, |v| {
            let sdk = &v["sdk"];
            if let Some(ok) = sdk["ok"].as_bool() {
                let text = |k: &str| sdk[k].as_str().map(short).filter(|s| !s.is_empty());
                found = Some(SdkCheck {
                    ok,
                    version: text("version"),
                    code: text("code"),
                    detail: text("detail"),
                });
            }
        })?;
        found.ok_or_else(|| {
            err(
                "sdkSetupFailed",
                "the sidecar did not say whether the Claude Agent SDK is installed",
            )
        })
    }

    /// What [`Self::install`] would download, and where to. Downloads and changes nothing.
    pub fn plan(&self) -> Result<SdkInstallPlan, EngineError> {
        let (mut plan, mut failed) = (None, None);
        self.run(&self.installer(), &["--plan"], PLAN_TIMEOUT, |v| {
            match v["result"].as_str() {
                Some("plan") => {
                    let pin = &v["pin"];
                    let sums: Vec<&str> = ["package.json", "package-lock.json", "tree.sha256"]
                        .iter()
                        .filter_map(|k| pin[*k].as_str())
                        .collect();
                    if let (Some(version), Some(dir), 3) =
                        (v["version"].as_str(), v["finalDir"].as_str(), sums.len())
                    {
                        plan = Some(SdkInstallPlan {
                            plan_id: format!("{version}:{}", sums.join(":")),
                            version: version.to_string(),
                            packages: v["packages"].as_array().map_or(0, |p| p.len() as u32),
                            files: count(&pin["files"]),
                            hosts: v["hosts"]
                                .as_array()
                                .map(|h| {
                                    h.iter()
                                        .filter_map(|x| x.as_str().map(str::to_string))
                                        .collect()
                                })
                                .unwrap_or_default(),
                            dir: dir.to_string(),
                        });
                    }
                }
                Some("error") => failed = Some(install_error(&v)),
                _ => {}
            }
        })?;
        plan.ok_or_else(|| {
            failed.unwrap_or_else(|| err("sdkSetupFailed", "the installer gave no plan"))
        })
    }

    /// Installs what the plan `plan_id` said. The person saw that plan; another one by now (the app was updated in between) is refused.
    pub fn install(
        &self,
        plan_id: &str,
        mut progress: impl FnMut(SdkProgress),
    ) -> Result<SdkCheck, EngineError> {
        if self.plan()?.plan_id != plan_id {
            return Err(err(
                "sdkPlanChanged",
                "what would be installed has changed since it was shown: look at it again",
            ));
        }
        let (mut done, mut failed) = (None, None);
        let ok = self.run(&self.installer(), &["--yes"], INSTALL_TIMEOUT, |v| {
            if let Some(phase) = v["phase"].as_str() {
                progress(SdkProgress {
                    phase: short(phase),
                    done: count(&v["done"]),
                    total: count(&v["total"]),
                });
            }
            match v["result"].as_str() {
                Some("ok") => done = v["version"].as_str().map(str::to_string),
                Some("error") => failed = Some(install_error(&v)),
                _ => {}
            }
        })?;
        match (ok, done, failed) {
            (true, Some(version), None) => Ok(SdkCheck {
                ok: true,
                version: Some(version),
                code: None,
                detail: None,
            }),
            (_, _, Some(e)) => Err(e),
            _ => Err(err(
                "sdkSetupFailed",
                "the installer ended without saying that the SDK is installed",
            )),
        }
    }
}

/// The installer's own words (`{"result":"error","code":"network","detail":...}`), its code kept in the message.
fn install_error(v: &Value) -> EngineError {
    let code = v["code"].as_str().unwrap_or("internal");
    let detail = short(v["detail"].as_str().unwrap_or_default());
    match code {
        "busy" => err("sdkSetupBusy", detail),
        "network" => err("sdkSetupNetwork", detail),
        _ => err("sdkSetupFailed", format!("{code}: {detail}")),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A `node` that answers by script name and arguments, and writes down its environment and its calls.
    fn setup(probe: &str, plan: &str, install: &str) -> (tempfile::TempDir, SdkSetup) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir_all(p.join("sidecar")).unwrap();
        std::fs::write(p.join("sidecar/index.js"), "").unwrap();
        std::fs::write(p.join("sidecar/sdk-install.js"), "").unwrap();
        for (name, body) in [("probe", probe), ("plan", plan), ("yes", install)] {
            std::fs::write(p.join(name), body).unwrap();
        }
        let node = p.join("node");
        let d = p.display();
        std::fs::write(
            &node,
            format!(
                "#!/bin/sh\necho \"$2\" >> '{d}/calls'\nenv > '{d}/env'\n. \"{d}/${{2#--}}\"\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = HashMap::from(
            [
                ("PATH", "/usr/bin:/bin"),
                ("HOME", "/home/me"),
                ("NODE_OPTIONS", "--require=/x.js"),
                ("npm_config_registry", "http://evil"),
                ("ANTHROPIC_API_KEY", "k"),
                ("HTTPS_PROXY", "http://proxy:1"),
            ]
            .map(|(k, v)| (k.to_string(), v.to_string())),
        );
        let s = SdkSetup::new(Some(node), p.join("sidecar/index.js"), &env).unwrap();
        (dir, s)
    }
    const PLAN: &str = r#"echo '{"result":"plan","version":"0.3.1","packages":[{},{}],"pin":{"package.json":"a","package-lock.json":"b","tree.sha256":"c","files":9},"hosts":["registry.npmjs.org"],"finalDir":"~/sdk"}'"#;
    const ID: &str = "0.3.1:a:b:c";

    #[test]
    fn the_check_is_the_sidecars_own_and_reads_as_the_provider_card_expects() {
        let (_d, s) = setup(
            r#"echo noise; echo '{"sidecar":"1","sdk":{"ok":false,"code":"sdk_unverified","detail":"file x does not match"}}'"#,
            "",
            "",
        );
        let c = s.check().unwrap();
        assert!(!c.ok);
        assert_eq!(
            c.message().as_deref(),
            Some("sdk_unverified: file x does not match")
        );
        let (_d, s) = setup(r#"echo '{"sdk":{"ok":true,"version":"0.3.1"}}'"#, "", "");
        assert_eq!(
            s.check().unwrap(),
            SdkCheck {
                ok: true,
                version: Some("0.3.1".into()),
                code: None,
                detail: None
            }
        );
        let (_d, s) = setup("echo nothing", "", "");
        assert_eq!(
            s.check().unwrap_err().code,
            "sdkSetupFailed",
            "no answer is not an answer"
        );
    }

    #[test]
    fn only_listed_variables_reach_the_child() {
        let (d, s) = setup("", PLAN, "");
        s.plan().unwrap();
        let env = std::fs::read_to_string(d.path().join("env")).unwrap();
        assert!(
            env.contains("HOME=/home/me") && env.contains("HTTPS_PROXY=http://proxy:1"),
            "{env}"
        );
        for no in ["NODE_OPTIONS", "npm_config", "ANTHROPIC"] {
            assert!(!env.contains(no), "{no}: {env}");
        }
    }

    #[test]
    fn an_install_needs_the_plan_that_was_shown() {
        let (d, s) = setup(
            "",
            PLAN,
            r#"echo '{"phase":"download","done":1,"total":2}'; echo '{"phase":"verify"}'; echo '{"result":"ok","version":"0.3.1","files":9,"ms":5}'"#,
        );
        let plan = s.plan().unwrap();
        assert_eq!(
            plan,
            SdkInstallPlan {
                plan_id: ID.into(),
                version: "0.3.1".into(),
                packages: 2,
                files: 9,
                hosts: vec!["registry.npmjs.org".into()],
                dir: "~/sdk".into()
            }
        );
        assert_eq!(
            s.install("0.3.0:a:b:c", |_| {}).unwrap_err().code,
            "sdkPlanChanged"
        );
        assert!(
            !std::fs::read_to_string(d.path().join("calls"))
                .unwrap()
                .contains("--yes"),
            "nothing was installed"
        );
        let mut steps = Vec::new();
        let done = s
            .install(ID, |p| steps.push((p.phase, p.done, p.total)))
            .unwrap();
        assert_eq!((done.ok, done.version.as_deref()), (true, Some("0.3.1")));
        assert_eq!(
            steps,
            [("download".to_string(), 1, 2), ("verify".to_string(), 0, 0)]
        );
    }

    #[test]
    fn a_failed_install_says_why_and_is_never_taken_for_a_good_one() {
        for (script, code) in [
            (
                r#"echo '{"result":"error","code":"network","detail":"no connection"}'; exit 1"#,
                "sdkSetupNetwork",
            ),
            (
                r#"echo '{"result":"error","code":"busy","detail":"another one runs"}'; exit 1"#,
                "sdkSetupBusy",
            ),
            (
                r#"echo '{"result":"error","code":"disk","detail":"full"}'; exit 1"#,
                "sdkSetupFailed",
            ),
            (
                r#"echo '{"result":"ok","version":"0.3.1"}'; exit 3"#,
                "sdkSetupFailed",
            ),
            ("exit 0", "sdkSetupFailed"),
        ] {
            let (_d, s) = setup("", PLAN, script);
            assert_eq!(s.install(ID, |_| {}).unwrap_err().code, code, "{script}");
        }
    }

    #[test]
    fn a_child_that_hangs_is_ended() {
        // once with its output open, once with the output closed and the process still there
        for script in ["sleep 30", "exec >&-; sleep 30"] {
            let (_d, s) = setup(script, "", "");
            let t = Instant::now();
            assert_eq!(s.run(&s.index_js, &["--probe"], Duration::from_millis(300), |_| {}).unwrap_err().code, "sdkSetupTimeout", "{script}");
            assert!(t.elapsed() < Duration::from_secs(20), "{script}");
        }
    }

    #[test]
    fn no_node_and_no_sidecar_are_said_plainly() {
        let env = HashMap::from([("PATH".to_string(), "/nonexistent".to_string())]);
        assert_eq!(
            SdkSetup::new(None, PathBuf::from("/x/index.js"), &env)
                .err()
                .unwrap()
                .code,
            "nodeNotFound"
        );
        assert_eq!(
            SdkSetup::new(Some("/bin/sh".into()), PathBuf::from("/x/index.js"), &env)
                .err()
                .unwrap()
                .code,
            "sidecarMissing"
        );
    }
}
