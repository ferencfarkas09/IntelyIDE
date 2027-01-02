//! Several Claude accounts on one computer, each with its own sign-in.
//!
//! An account is a name and a folder of its own (`<data>/accounts/<id>`), which the claude CLI gets as `CLAUDE_CONFIG_DIR`: the way its
//! documentation describes for a work and a personal account side by side. The CLI signs in through Anthropic's own page and keeps the login
//! itself (on macOS in the Keychain, one entry per folder; else in a file in that folder). IntelyIDE never reads, stores or passes on a
//! login: it asks the CLI whether it is signed in and takes two facts from the answer, never the e-mail address or the organisation.
//!
//! The login the user already had is no entry of the list (`None` everywhere): its folder is left alone. The folders are inside the IDE's
//! state folder, which every agent is kept out of (`Jail::with_state_dir`).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use intely_agent_core::events::log::create_private_dir_all;
use intely_core::EngineError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The variable that names the folder of an account.
pub const CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";
pub const MAX_ACCOUNTS: usize = 12;
const MAX_NAME: usize = 40;
/// The colours the window knows; anything else is dropped.
pub const COLORS: [&str; 6] = ["violet", "blue", "green", "amber", "rose", "teal"];
const ASK_TIMEOUT: Duration = Duration::from_secs(20);
/// The answer of `claude auth status` is a few hundred bytes.
const MAX_ANSWER: u64 = 64 * 1024;

/// One reader-writer of the list at a time (several windows, one file).
static FILE: Mutex<()> = Mutex::new(());

fn file_lock() -> MutexGuard<'static, ()> {
    FILE.lock().unwrap_or_else(|e| e.into_inner())
}

fn err(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::new(code, message)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    /// What the user calls it ("Work").
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub created_at: u64,
}

/// What the CLI says about an account. Nothing that names a person is taken over.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    pub logged_in: bool,
    /// The plan in the CLI's own word ("max", "pro", "team").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
}

impl AccountStatus {
    fn parse(answer: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(answer.trim()).ok()?;
        let word = |s: &str| !s.is_empty() && s.len() <= 24 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        Some(Self { logged_in: v["loggedIn"].as_bool()?, plan: v["subscriptionType"].as_str().filter(|s| word(s)).map(str::to_owned) })
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Listed {
    #[serde(default)]
    accounts: Vec<Account>,
}

/// The list (`accounts.json`) and the folders next to it.
#[derive(Debug, Clone)]
pub struct AccountStore {
    root: PathBuf,
}

/// An id is made by [`AccountStore::create`]: 12 hex digits, so it can never lead out of the folder.
fn valid_id(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn checked_name(name: &str) -> Result<String, EngineError> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(err("accountName", format!("a name of 1 to {MAX_NAME} characters is needed")));
    }
    Ok(name)
}

fn known_color(color: Option<&str>) -> Option<String> {
    color.filter(|c| COLORS.contains(c)).map(str::to_owned)
}

pub(crate) fn unknown(id: &str) -> EngineError {
    err("accountUnknown", "this Claude account is no longer in Settings; continue the work in a new run").with_detail(if valid_id(id) { id } else { "" })
}

impl AccountStore {
    pub fn new(data_dir: &Path) -> Self {
        Self { root: data_dir.join("accounts") }
    }

    fn list_path(&self) -> PathBuf {
        self.root.join("accounts.json")
    }

    fn read(&self) -> Result<Vec<Account>, EngineError> {
        let text = match std::fs::read(self.list_path()) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(err("accountsFile", e.to_string())),
        };
        // a damaged list is an error, not "no accounts": the next write would forget them while their logins stay behind
        let listed: Listed = serde_json::from_slice(&text).map_err(|e| err("accountsFile", format!("accounts.json cannot be read: {e}")))?;
        Ok(listed.accounts.into_iter().filter(|a| valid_id(&a.id)).collect())
    }

    fn write(&self, accounts: Vec<Account>) -> Result<(), EngineError> {
        let io = |e: std::io::Error| err("accountsFile", e.to_string());
        create_private_dir_all(&self.root).map_err(io)?;
        let bytes = serde_json::to_vec_pretty(&Listed { accounts }).map_err(|e| err("accountsFile", e.to_string()))?;
        intely_core::registry::fsutil::write_atomic(&self.list_path(), &bytes, 0o600, None).map_err(io)
    }

    pub fn list(&self) -> Result<Vec<Account>, EngineError> {
        let _g = file_lock();
        self.read()
    }

    /// The folder of a listed account; an id that is not (or no longer) listed is refused, so a run never starts with the wrong login.
    pub fn dir(&self, id: &str) -> Result<PathBuf, EngineError> {
        let _g = file_lock();
        if !valid_id(id) || !self.read()?.iter().any(|a| a.id == id) {
            return Err(unknown(id));
        }
        let dir = self.root.join(id);
        create_private_dir_all(&dir).map_err(|e| err("accountsFile", e.to_string()))?;
        Ok(dir)
    }

    pub fn create(&self, name: &str, color: Option<&str>) -> Result<Account, EngineError> {
        let name = checked_name(name)?;
        let _g = file_lock();
        let mut all = self.read()?;
        if all.len() >= MAX_ACCOUNTS {
            return Err(err("accountLimit", format!("at most {MAX_ACCOUNTS} accounts")));
        }
        if all.iter().any(|a| a.name.to_lowercase() == name.to_lowercase()) {
            return Err(err("accountNameTaken", "another account has this name"));
        }
        let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let account = Account { id, name, color: known_color(color), created_at: now };
        create_private_dir_all(&self.root.join(&account.id)).map_err(|e| err("accountsFile", e.to_string()))?;
        all.push(account.clone());
        self.write(all)?;
        Ok(account)
    }

    pub fn update(&self, id: &str, name: &str, color: Option<&str>) -> Result<Account, EngineError> {
        let name = checked_name(name)?;
        let _g = file_lock();
        let mut all = self.read()?;
        if all.iter().any(|a| a.id != id && a.name.to_lowercase() == name.to_lowercase()) {
            return Err(err("accountNameTaken", "another account has this name"));
        }
        let slot = all.iter_mut().find(|a| a.id == id).ok_or_else(|| unknown(id))?;
        slot.name = name;
        slot.color = known_color(color);
        let out = slot.clone();
        self.write(all)?;
        Ok(out)
    }

    /// Takes the account off the list and deletes its folder (the CLI's own transcripts of its runs are in there). The caller has signed
    /// it out first. The folder goes first: when that fails the account stays listed and can be removed again.
    pub(crate) fn forget(&self, id: &str) -> Result<(), EngineError> {
        let _g = file_lock();
        let mut all = self.read()?;
        let before = all.len();
        all.retain(|a| a.id != id);
        if !valid_id(id) || all.len() == before {
            return Err(unknown(id));
        }
        let dir = self.root.join(id);
        // (a link in its place is taken away as a link: what it points to is not ours)
        let gone = match std::fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(&dir),
            Ok(_) => std::fs::remove_file(&dir),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        gone.map_err(|e| err("accountsFile", format!("the folder of the account cannot be deleted: {e}")))?;
        self.write(all)
    }
}

/// `claude auth <verb>` for the login in `dir` (`None` = the user's own), with the scrubbed environment of a run. Returns what it printed.
fn ask(bin: &Path, vars: &BTreeMap<String, String>, dir: Option<&Path>, verb: &str) -> Result<String, EngineError> {
    let mut cmd = Command::new(bin);
    cmd.args(["auth", verb]).env_clear().envs(vars).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(dir) = dir {
        cmd.env(CONFIG_DIR, dir);
    }
    let failed = |e: std::io::Error| err("accountAsk", format!("claude auth {verb}: {e}"));
    let mut child = cmd.spawn().map_err(failed)?;
    let out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(out) = out {
            let _ = out.take(MAX_ANSWER).read_to_string(&mut text);
        }
        text
    });
    let deadline = Instant::now() + ASK_TIMEOUT;
    loop {
        match child.try_wait() {
            // (signed out is exit code 1 with a full answer, so the code alone says nothing)
            Ok(Some(_)) => return Ok(reader.join().unwrap_or_default()),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(15)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err("accountAsk", format!("claude auth {verb} did not answer within {} s", ASK_TIMEOUT.as_secs())));
            }
            Err(e) => return Err(failed(e)),
        }
    }
}

pub(crate) fn status(bin: &Path, vars: &BTreeMap<String, String>, dir: Option<&Path>) -> Result<AccountStatus, EngineError> {
    AccountStatus::parse(&ask(bin, vars, dir, "status")?).ok_or_else(|| err("accountAsk", "this version of claude does not say whether it is signed in; update it"))
}

/// Signs the account out, so no login stays behind in the Keychain when its folder goes.
pub(crate) fn sign_out(bin: &Path, vars: &BTreeMap<String, String>, dir: &Path) -> Result<(), EngineError> {
    if !status(bin, vars, Some(dir))?.logged_in {
        return Ok(());
    }
    ask(bin, vars, Some(dir), "logout")?;
    if status(bin, vars, Some(dir))?.logged_in {
        return Err(err("accountLogout", "claude is still signed in to this account; nothing was removed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_is_a_name_and_a_private_folder_of_its_own() {
        let d = tempfile::tempdir().unwrap();
        let s = AccountStore::new(d.path());
        assert!(s.list().unwrap().is_empty());
        let a = s.create("  My   work ", Some("blue")).unwrap();
        assert_eq!((a.name.as_str(), a.color.as_deref()), ("My work", Some("blue")));
        let b = s.create("Home", Some("url(x)")).unwrap();
        assert_eq!(b.color, None, "an unknown colour is dropped");
        assert_ne!(s.dir(&a.id).unwrap(), s.dir(&b.id).unwrap());
        assert!(s.dir(&a.id).unwrap().starts_with(d.path().join("accounts")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&s.dir(&a.id).unwrap()), mode(&s.list_path())), (0o700, 0o600));
        }
        assert_eq!(s.update(&b.id, "Private", Some("rose")).unwrap().name, "Private");
        assert_eq!(s.list().unwrap().iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["My work", "Private"]);
    }

    #[test]
    fn bad_names_twins_and_too_many_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let s = AccountStore::new(d.path());
        for bad in ["", "   ", "a\u{7}b", &"x".repeat(MAX_NAME + 1)] {
            assert_eq!(s.create(bad, None).unwrap_err().code, "accountName", "{bad:?}");
        }
        let a = s.create("Work", None).unwrap();
        assert_eq!(s.create("WORK", None).unwrap_err().code, "accountNameTaken");
        assert!(s.update(&a.id, "work", None).is_ok(), "its own name in another case");
        for i in 1..MAX_ACCOUNTS {
            s.create(&format!("n{i}"), None).unwrap();
        }
        assert_eq!(s.create("one more", None).unwrap_err().code, "accountLimit");
    }

    #[test]
    fn only_a_listed_id_has_a_folder() {
        let d = tempfile::tempdir().unwrap();
        let s = AccountStore::new(d.path());
        let a = s.create("Work", None).unwrap();
        for bad in ["", "..", "../../etc", "0123456789ab", "ABCDEF012345"] {
            assert_eq!(s.dir(bad).unwrap_err().code, "accountUnknown", "{bad}");
            assert_eq!(s.forget(bad).unwrap_err().code, "accountUnknown", "{bad}");
        }
        std::fs::write(s.dir(&a.id).unwrap().join("x"), "1").unwrap();
        s.forget(&a.id).unwrap();
        assert!(!d.path().join("accounts").join(&a.id).exists() && s.list().unwrap().is_empty());
        assert_eq!(s.dir(&a.id).unwrap_err().code, "accountUnknown");
    }

    #[test]
    fn a_damaged_list_is_an_error_and_is_not_written_over() {
        let d = tempfile::tempdir().unwrap();
        let s = AccountStore::new(d.path());
        s.create("Work", None).unwrap();
        std::fs::write(s.list_path(), "{ half").unwrap();
        assert_eq!(s.list().unwrap_err().code, "accountsFile");
        assert_eq!(s.create("Home", None).unwrap_err().code, "accountsFile");
        assert_eq!(std::fs::read_to_string(s.list_path()).unwrap(), "{ half");
    }

    #[test]
    fn the_answer_of_the_cli_gives_two_facts_and_no_person() {
        let s = AccountStatus::parse(r#"{"loggedIn":true,"email":"a@example.com","orgName":"Acme","subscriptionType":"max"}"#).unwrap();
        assert_eq!(s, AccountStatus { logged_in: true, plan: Some("max".into()) });
        assert!(!serde_json::to_string(&s).unwrap().contains("example"));
        assert_eq!(AccountStatus::parse(r#"{"loggedIn":false,"subscriptionType":"a b <i>"}"#), Some(AccountStatus::default()));
        assert_eq!(AccountStatus::parse("Not logged in"), None);
    }

    /// A stand-in for the CLI: signed in while `login` exists in the folder it is given, and it writes down what it was asked.
    #[cfg(unix)]
    fn fake_claude(dir: &Path, logout_works: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("claude");
        let logout = if logout_works { "rm -f \"$CLAUDE_CONFIG_DIR/login\"" } else { ":" };
        let script = format!("#!/bin/sh\necho \"$2 $CLAUDE_CONFIG_DIR\" >> \"{}/asked\"\nif [ \"$2\" = logout ]; then {logout}; exit 0; fi\nif [ -f \"$CLAUDE_CONFIG_DIR/login\" ]; then echo '{{\"loggedIn\":true,\"subscriptionType\":\"pro\"}}'; else echo '{{\"loggedIn\":false}}'; exit 1; fi\n", dir.display());
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[cfg(unix)]
    #[test]
    fn signing_out_is_checked_before_anything_is_deleted() {
        let d = tempfile::tempdir().unwrap();
        let s = AccountStore::new(d.path());
        let dir = s.dir(&s.create("Work", None).unwrap().id).unwrap();
        let vars = BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]);
        let stuck = fake_claude(d.path(), false);
        assert_eq!(status(&stuck, &vars, Some(&dir)).unwrap(), AccountStatus::default(), "signed out is exit code 1 with an answer");
        std::fs::write(dir.join("login"), "").unwrap();
        assert_eq!(status(&stuck, &vars, Some(&dir)).unwrap(), AccountStatus { logged_in: true, plan: Some("pro".into()) });
        assert_eq!(sign_out(&stuck, &vars, &dir).unwrap_err().code, "accountLogout");
        sign_out(&fake_claude(d.path(), true), &vars, &dir).unwrap();
        assert!(!dir.join("login").exists());
        let asked = std::fs::read_to_string(d.path().join("asked")).unwrap();
        assert!(asked.lines().all(|l| l.ends_with(&dir.display().to_string())), "{asked}");
    }
}
