//! Several Claude accounts on one computer, each with its own sign-in.
//!
//! An account is a name and a folder of its own (`<data>/accounts/<id>`), which the claude CLI gets as `CLAUDE_CONFIG_DIR`: the way its
//! documentation describes for a work and a personal account side by side. The CLI signs in through Anthropic's own page and keeps the login
//! itself (on macOS in the Keychain, one entry per folder; else in a file in that folder). IntelyIDE never reads, stores or passes on a
//! login: it asks the CLI whether it is signed in and takes two facts from the answer, never the e-mail address or the organisation.
//!
//! The login the user already had is no entry of the list (`None` everywhere): its folder is left alone. The folders are inside the IDE's
//! state folder, which every agent is kept out of (`Jail::with_state_dir`).
//!
//! A repository or a workspace can have an account of its own ([`Projects`]): a run that names none works with it, whoever starts the run.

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

/// What a request or a repository says to mean the login of this computer, where saying nothing means "the account of the project".
pub const OWN: &str = "own";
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

/// Which account the runs of a project work with. A repository goes before the workspace it is in; what has no entry works with the login
/// of this computer. Repositories are kept by folder, so one that is in two workspaces has one account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Projects {
    /// Folder -> account id, or [`OWN`] (not the account of the workspace).
    #[serde(default)]
    pub repos: BTreeMap<String, String>,
    /// Workspace id -> account id.
    #[serde(default)]
    pub workspaces: BTreeMap<String, String>,
}

impl Projects {
    fn is_empty(&self) -> bool {
        self.repos.is_empty() && self.workspaces.is_empty()
    }

    fn of(&self, repo: &Path, workspace: Option<&str>) -> Option<&str> {
        let id = self.repos.get(&key(repo)).or_else(|| self.workspaces.get(workspace?))?;
        (id != OWN).then_some(id.as_str())
    }
}

fn key(repo: &Path) -> String {
    repo.to_string_lossy().into_owned()
}

/// What an account is given to.
#[derive(Debug, Clone, Copy)]
pub enum Project<'a> {
    Repo(&'a Path),
    Workspace(&'a str),
}

#[derive(Default, Serialize, Deserialize)]
struct Listed {
    #[serde(default)]
    accounts: Vec<Account>,
    #[serde(default, skip_serializing_if = "Projects::is_empty")]
    projects: Projects,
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

    fn read(&self) -> Result<Listed, EngineError> {
        let text = match std::fs::read(self.list_path()) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Listed::default()),
            Err(e) => return Err(err("accountsFile", e.to_string())),
        };
        // a damaged list is an error, not "no accounts": the next write would forget them while their logins stay behind
        let mut listed: Listed = serde_json::from_slice(&text).map_err(|e| err("accountsFile", format!("accounts.json cannot be read: {e}")))?;
        listed.accounts.retain(|a| valid_id(&a.id));
        Ok(listed)
    }

    fn write(&self, listed: &Listed) -> Result<(), EngineError> {
        let io = |e: std::io::Error| err("accountsFile", e.to_string());
        create_private_dir_all(&self.root).map_err(io)?;
        let bytes = serde_json::to_vec_pretty(listed).map_err(|e| err("accountsFile", e.to_string()))?;
        intely_core::registry::fsutil::write_atomic(&self.list_path(), &bytes, 0o600, None).map_err(io)
    }

    pub fn list(&self) -> Result<Vec<Account>, EngineError> {
        let _g = file_lock();
        Ok(self.read()?.accounts)
    }

    /// The folder of a listed account; an id that is not (or no longer) listed is refused, so a run never starts with the wrong login.
    pub fn dir(&self, id: &str) -> Result<PathBuf, EngineError> {
        let _g = file_lock();
        if !valid_id(id) || !self.read()?.accounts.iter().any(|a| a.id == id) {
            return Err(unknown(id));
        }
        let dir = self.root.join(id);
        create_private_dir_all(&dir).map_err(|e| err("accountsFile", e.to_string()))?;
        Ok(dir)
    }

    pub fn create(&self, name: &str, color: Option<&str>) -> Result<Account, EngineError> {
        let name = checked_name(name)?;
        let _g = file_lock();
        let mut listed = self.read()?;
        let all = &mut listed.accounts;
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
        self.write(&listed)?;
        Ok(account)
    }

    pub fn update(&self, id: &str, name: &str, color: Option<&str>) -> Result<Account, EngineError> {
        let name = checked_name(name)?;
        let _g = file_lock();
        let mut listed = self.read()?;
        let all = &mut listed.accounts;
        if all.iter().any(|a| a.id != id && a.name.to_lowercase() == name.to_lowercase()) {
            return Err(err("accountNameTaken", "another account has this name"));
        }
        let slot = all.iter_mut().find(|a| a.id == id).ok_or_else(|| unknown(id))?;
        slot.name = name;
        slot.color = known_color(color);
        let out = slot.clone();
        self.write(&listed)?;
        Ok(out)
    }

    /// Takes the account off the list and deletes its folder (the CLI's own transcripts of its runs are in there). The caller has signed
    /// it out first. The folder goes first: when that fails the account stays listed and can be removed again.
    pub(crate) fn forget(&self, id: &str) -> Result<(), EngineError> {
        let _g = file_lock();
        let mut listed = self.read()?;
        let before = listed.accounts.len();
        listed.accounts.retain(|a| a.id != id);
        // (its projects go back to the workspace's account, or to the login of this computer; the window says so before)
        listed.projects.repos.retain(|_, a| a != id);
        listed.projects.workspaces.retain(|_, a| a != id);
        if !valid_id(id) || listed.accounts.len() == before {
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
        self.write(&listed)
    }

    pub fn projects(&self) -> Result<Projects, EngineError> {
        let _g = file_lock();
        Ok(self.read()?.projects)
    }

    /// Gives a project an account. `None` takes it away again; a repository then follows its workspace, and one with [`OWN`] does not.
    pub fn assign(&self, project: Project<'_>, account: Option<&str>) -> Result<(), EngineError> {
        let _g = file_lock();
        let mut listed = self.read()?;
        if let Some(id) = account.filter(|a| *a != OWN) {
            if !listed.accounts.iter().any(|a| a.id == id) {
                return Err(unknown(id));
            }
        }
        let (map, key, account) = match project {
            Project::Repo(path) => (&mut listed.projects.repos, key(path), account),
            // (above the workspace there is only the login of this computer)
            Project::Workspace(id) => (&mut listed.projects.workspaces, id.to_owned(), account.filter(|a| *a != OWN)),
        };
        match account {
            Some(a) => map.insert(key, a.to_owned()),
            None => map.remove(&key),
        };
        self.write(&listed)
    }

    /// The account the projects of a run ask for (`None` = the login of this computer). Repositories of different accounts are refused: a
    /// run has one login, and which of them may see the other's code is not ours to guess.
    pub fn for_repos<'a>(&self, repos: impl IntoIterator<Item = &'a Path>, workspace: Option<&str>) -> Result<Option<String>, EngineError> {
        let projects = self.projects()?;
        let mut asked = repos.into_iter().map(|r| projects.of(r, workspace));
        let first = asked.next().flatten();
        if asked.any(|a| a != first) {
            return Err(err("accountConflict", "the repositories of this run belong to different Claude accounts; choose one in New run"));
        }
        Ok(first.map(str::to_owned))
    }

    /// A repository was found again in another folder: its account goes along.
    pub fn repo_moved(&self, from: &Path, to: &Path) -> Result<(), EngineError> {
        let _g = file_lock();
        let mut listed = self.read()?;
        let Some(account) = listed.projects.repos.get(&key(from)).cloned() else { return Ok(()) };
        // (the old entry stays: another workspace may still have the repository there)
        listed.projects.repos.entry(key(to)).or_insert(account);
        self.write(&listed)
    }

    /// The copy of a workspace works with the same account.
    pub fn workspace_copied(&self, from: &str, to: &str) -> Result<(), EngineError> {
        let _g = file_lock();
        let mut listed = self.read()?;
        let Some(account) = listed.projects.workspaces.get(from).cloned() else { return Ok(()) };
        listed.projects.workspaces.insert(to.to_owned(), account);
        self.write(&listed)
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
    fn a_repository_goes_before_its_workspace_and_two_accounts_in_one_run_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let s = AccountStore::new(d.path());
        let (work, client) = (s.create("Work", None).unwrap().id, s.create("Client", None).unwrap().id);
        let (a, b, c) = (Path::new("/p/a"), Path::new("/p/b"), Path::new("/p/c"));
        assert_eq!(s.for_repos([a, b], Some("w1")).unwrap(), None, "nothing is assigned");
        s.assign(Project::Workspace("w1"), Some(&work)).unwrap();
        assert_eq!(s.for_repos([a, b], Some("w1")).unwrap().as_ref(), Some(&work));
        assert_eq!((s.for_repos([a], Some("w2")).unwrap(), s.for_repos([a], None).unwrap()), (None, None), "another workspace, or none");
        s.assign(Project::Repo(b), Some(&client)).unwrap();
        s.assign(Project::Repo(c), Some(OWN)).unwrap();
        assert_eq!(s.for_repos([b], Some("w1")).unwrap().as_ref(), Some(&client));
        assert_eq!(s.for_repos([c], Some("w1")).unwrap(), None, "its own login although the workspace has an account");
        for mixed in [[a, b], [b, c], [c, a]] {
            assert_eq!(s.for_repos(mixed, Some("w1")).unwrap_err().code, "accountConflict");
        }
        assert_eq!(s.assign(Project::Repo(a), Some("0123456789ab")).unwrap_err().code, "accountUnknown");
        s.assign(Project::Repo(b), None).unwrap();
        assert_eq!(s.for_repos([a, b], Some("w1")).unwrap().as_ref(), Some(&work), "it follows the workspace again");
        s.assign(Project::Workspace("w1"), Some(OWN)).unwrap();
        assert!(s.projects().unwrap().workspaces.is_empty());
    }

    #[test]
    fn a_project_keeps_its_account_when_it_moves_and_loses_it_with_the_account() {
        let d = tempfile::tempdir().unwrap();
        let s = AccountStore::new(d.path());
        let work = s.create("Work", None).unwrap().id;
        s.repo_moved(Path::new("/old"), Path::new("/new")).unwrap();
        s.workspace_copied("w1", "w2").unwrap();
        assert!(s.projects().unwrap().is_empty());
        s.assign(Project::Repo(Path::new("/old")), Some(&work)).unwrap();
        s.assign(Project::Workspace("w1"), Some(&work)).unwrap();
        s.repo_moved(Path::new("/old"), Path::new("/new")).unwrap();
        s.workspace_copied("w1", "w2").unwrap();
        s.update(&work, "Company", None).unwrap();
        assert_eq!(s.for_repos([Path::new("/new")], None).unwrap().as_ref(), Some(&work));
        assert_eq!(s.for_repos([Path::new("/x")], Some("w2")).unwrap().as_ref(), Some(&work));
        s.forget(&work).unwrap();
        assert!(s.projects().unwrap().is_empty());
    }

    #[test]
    fn a_damaged_list_is_an_error_and_is_not_written_over() {
        let d = tempfile::tempdir().unwrap();
        let s = AccountStore::new(d.path());
        s.create("Work", None).unwrap();
        std::fs::write(s.list_path(), "{ half").unwrap();
        assert_eq!(s.list().unwrap_err().code, "accountsFile");
        assert_eq!(s.create("Home", None).unwrap_err().code, "accountsFile");
        assert_eq!(s.for_repos([Path::new("/a")], None).unwrap_err().code, "accountsFile", "not the login of this computer by mistake");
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
