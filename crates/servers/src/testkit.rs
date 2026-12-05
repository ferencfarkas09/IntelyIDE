//! Test helpers: a fake `ssh` that runs the "remote" command locally under a temporary HOME.
//!
//! It models what the real ssh does: options are dropped, the destination is ignored, and the remaining arguments are
//! joined with spaces and handed to a shell as ONE command string. Tests never touch the process environment: the
//! server home and the stub directory are written into the fake script itself.

use crate::cfg::ServerCfg;
use crate::ssh::Ssh;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub fn test_cfg() -> ServerCfg {
    ServerCfg {
        id: "big".into(),
        name: "Big".into(),
        destination: "big.example.com".into(),
        port: None,
        root: "~/work".into(),
        max_agents: 4,
        enabled: true,
        repo_paths: Default::default(),
        ..Default::default()
    }
}

pub fn write_exec(p: &Path, body: &str) {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(p, body).unwrap();
    make_exec(p);
}

pub fn make_exec(p: &Path) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn is_exec(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

pub struct Fake {
    pub dir: TempDir,
    /// The "server" home.
    pub home: PathBuf,
    /// Directory in front of PATH on the "server" (stubs for node, claude, git).
    pub stubs: PathBuf,
    pub ssh: Ssh,
    pub cfg: ServerCfg,
    /// The fake's own folder (log, switches).
    pub root: PathBuf,
}

impl Fake {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Resolve symlinks (macOS /var -> /private/var) so paths compare equal to what the shell prints.
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let home = root.join("home");
        let stubs = root.join("stubs");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&stubs).unwrap();
        let bin = root.join("fake-ssh");
        let script = format!(
            r#"#!/bin/sh
# intely-ssh-test-double
FAKE='{root}'
batch=yes; npp=3; alias=; key=
{{ printf 'ARGV:'; for a in "$@"; do printf ' [%s]' "$a"; done; printf '\n'; env | sed 's/^/ENV: /'; }} >> "$FAKE/ssh.log"
while [ $# -gt 0 ]; do
  case "$1" in
    --) shift; break;;
    -o) case "$2" in BatchMode=*) batch=${{2#*=}};; NumberOfPasswordPrompts=*) npp=${{2#*=}};; HostKeyAlias=*) alias=${{2#*=}};; esac; shift 2;;
    -i) key="$2"; shift 2;;
    -p|-J|-F) shift 2;;
    -*) shift;;
    *) break;;
  esac
done
dest="$1"; shift
case "$dest" in
  refused.test) echo "ssh: connect to host $dest port 22: Connection refused" >&2; exit 255;;
  unknownkey.test) printf 'No ED25519 host key is known for %s and you have requested strict checking.\nHost key verification failed.\n' "$dest" >&2; exit 255;;
  changedkey.test) printf '@@@@@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n@@@@@@@@\nHost key for %s has changed and you have requested strict checking.\nHost key verification failed.\n' "$dest" >&2; exit 255;;
  badkey.test) echo "Host key verification failed." >&2; exit 255;;
  denied.test) echo "dev@$dest: Permission denied (publickey,password)." >&2; exit 255;;
esac
# a server that only takes a password: asks askpass like ssh does (the exact prompt, the number of prompts it was given) and compares the hash
if [ -f "$FAKE/pwhash" ] && [ "$batch" = no ]; then
  [ -f "$FAKE/slow" ] && sleep 0.5
  want=$(cat "$FAKE/pwhash"); i=0; ok=0
  user=${{dest%%@*}}; host=${{dest#*@}}; phost=${{alias:-$host}}
  while [ $i -lt $npp ]; do
    i=$((i+1))
    got=$("$SSH_ASKPASS" "${{user}}@${{phost}}'s password: " 2>/dev/null); rc=$?
    echo "ASKPASS try=$i rc=$rc" >> "$FAKE/ssh.log"
    h=$(printf %s "$got" | sha256sum | cut -d' ' -f1)
    if [ $rc -eq 0 ] && [ "$h" = "$want" ]; then ok=1; break; fi
  done
  if [ $ok != 1 ]; then echo "$dest: Permission denied (publickey,password)." >&2; exit 255; fi
  if [ -f "$FAKE/echo-pw" ]; then echo "debug1: Authentication succeeded with password $got" >&2; echo "server banner: $got"; fi
fi
# BatchMode: no password prompt is possible; the server takes the key installed in its authorized_keys, or nothing
if [ "$batch" = yes ] && {{ [ -f "$FAKE/pwhash" ] || [ -f "$FAKE/needkey" ]; }}; then
  ok=0
  if [ -f "$FAKE/needkey" ] && [ -n "$key" ] && [ -f "$key.pub" ] && [ -f '{home}/.ssh/authorized_keys' ]; then
    k=$(awk '{{print $2}}' "$key.pub"); grep -qF -- "$k" '{home}/.ssh/authorized_keys' && ok=1
  fi
  if [ $ok != 1 ]; then m=publickey,password; [ -f "$FAKE/methods" ] && m=$(cat "$FAKE/methods"); echo "$dest: Permission denied ($m)." >&2; exit 255; fi
fi
HOME='{home}'; export HOME
PATH='{stubs}':/usr/bin:/bin:/usr/sbin:/sbin; export PATH
cd "$HOME"
exec sh -c "$*"
"#,
            root = root.display(),
            home = home.display(),
            stubs = stubs.display()
        );
        write_exec(&bin, &script);
        // The server's PATH is hermetic: only the stubs plus the system dirs. git is the one real tool tests use.
        if let Some(git) = find_in_path("git") {
            write_exec(&stubs.join("git"), &format!("#!/bin/sh\nexec '{}' \"$@\"\n", git.display()));
        }
        let ssh = Ssh { bin, control_dir: root.join("cd"), known_hosts: None, jail_mode: None, credentials: None, askpass_root: None, known_hosts_problem: None, logins: Default::default() };
        Self { dir, home, stubs, ssh, cfg: test_cfg(), root }
    }

    /// Makes the "server" run as an unprivileged user (uid 65534) when the tests run as root, so that permission bits really bite
    /// (root ignores a 0555 folder). Call it after the fixture is laid out. `true` = commands on the "server" now run without root's powers
    /// (always the case when the tests do not run as root); `false` = could not switch, so a test that needs it must say so and return.
    pub fn as_plain_user(&self) -> bool {
        // SAFETY: geteuid has no preconditions
        if unsafe { libc::geteuid() } != 0 {
            return true;
        }
        let ok = |c: &mut std::process::Command| c.status().map(|s| s.success()).unwrap_or(false);
        let r = &self.root;
        if !ok(std::process::Command::new("chown").args(["-R", "65534:65534"]).arg(r))
            || !ok(std::process::Command::new("chmod").arg("755").arg(r))
        {
            return false;
        }
        let script = std::fs::read_to_string(&self.ssh.bin).unwrap();
        let swapped = script.replace("exec sh -c \"$*\"", "exec setpriv --reuid=65534 --regid=65534 --clear-groups sh -c \"$*\"");
        if swapped == script {
            return false;
        }
        std::fs::write(&self.ssh.bin, swapped).unwrap();
        // does it work (setpriv present, the folders readable)?
        ok(std::process::Command::new(&self.ssh.bin).args(["x@y.test", "test", "-O", &self.home.to_string_lossy()]))
    }

    /// Everything the fake `ssh` was started with: arguments, environment, and what it asked askpass.
    pub fn log(&self) -> String {
        std::fs::read_to_string(self.root.join("ssh.log")).unwrap_or_default()
    }

    /// How many times the fake `ssh` was started.
    pub fn starts(&self) -> usize {
        self.log().lines().filter(|l| l.starts_with("ARGV:") && !l.contains("[PreferredAuthentications=none]")).count()
    }

    /// The "server" now only takes this password (its SHA-256 is kept, not the password).
    pub fn require_password(&self, password: &str) {
        let out = std::process::Command::new("sh").arg("-c").arg(format!("printf %s {} | sha256sum | cut -d' ' -f1", crate::quote::sh_quote(password))).output().unwrap();
        std::fs::write(self.root.join("pwhash"), String::from_utf8_lossy(&out.stdout).trim()).unwrap();
    }

    /// The "server" takes half a second before it asks for the password, so concurrent callers overlap.
    pub fn slow_login(&self) {
        std::fs::write(self.root.join("slow"), "").unwrap();
    }

    /// The methods the "server" lists when it refuses a login without credentials (`publickey,keyboard-interactive` for a PAM-only server).
    pub fn offer_methods(&self, methods: &str) {
        std::fs::write(self.root.join("methods"), methods).unwrap();
    }

    /// The "server" echoes the password it received, on stderr and stdout (a hostile or broken server).
    pub fn echo_password(&self) {
        std::fs::write(self.root.join("echo-pw"), "").unwrap();
    }

    /// The "server" takes a key only when its public half is in `authorized_keys`.
    pub fn require_key(&self) {
        std::fs::write(self.root.join("needkey"), "").unwrap();
    }

    /// A stub program in front of PATH on the "server".
    pub fn stub(&self, name: &str, body: &str) {
        let _ = std::fs::remove_file(self.stubs.join(name));
        write_exec(&self.stubs.join(name), &format!("#!/bin/sh\n{body}\n"));
    }

    /// A stub `node` that answers `--version` and runs script files with `/bin/sh`, so tests need no real Node.
    pub fn stub_node(&self, version: &str) {
        self.stub(
            "node",
            &format!("case \"$1\" in --version) echo {version}; exit 0;; esac\nexec /bin/sh \"$@\""),
        );
    }

    pub fn stub_claude(&self) {
        self.stub("claude", "echo '2.1.0 (Claude Code)'");
    }

    /// A resources dir like the one inside the .app: sidecar/{index.js,sdk-install.js,package.json}, sdk-pin/.
    /// The "JavaScript" is shell, run by the stub node.
    pub fn resources(&self, name: &str, sdk_ok: bool) -> PathBuf {
        let r = self.dir.path().join(name);
        let side = r.join("sidecar");
        std::fs::create_dir_all(&side).unwrap();
        std::fs::create_dir_all(r.join("sdk-pin")).unwrap();
        let sdk = if sdk_ok {
            r#"{"ok":true,"version":"0.3.1"}"#
        } else {
            r#"{"ok":false,"code":"sdk_missing","detail":"not installed"}"#
        };
        std::fs::write(
            side.join("index.js"),
            format!(
                "case \"$*\" in *--probe*) echo '{{\"sidecar\":\"t\",\"sdk\":{sdk}}}';; *) echo \"sidecar $*\";; esac\n"
            ),
        )
        .unwrap();
        // The installer leaves a marker in HOME so a test can see that it ran, and prints JSON lines.
        std::fs::write(
            side.join("sdk-install.js"),
            "echo run >> \"$HOME/sdk-install-ran\"\necho '{\"stage\":\"download\",\"detail\":\"fetching\"}'\necho '{\"result\":\"ok\",\"version\":\"0.3.1\",\"files\":3,\"ms\":5}'\n",
        )
        .unwrap();
        std::fs::write(side.join("package.json"), "{}").unwrap();
        std::fs::create_dir_all(r.join("claude-pin")).unwrap();
        std::fs::write(
            r.join("claude-pin/package.json"),
            r#"{"dependencies":{"@anthropic-ai/claude-code":"2.1.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            r.join("claude-pin/package-lock.json"),
            r#"{"packages":{"":{"dependencies":{"@anthropic-ai/claude-code":"2.1.0"}},"node_modules/@anthropic-ai/claude-code":{"version":"2.1.0"}}}"#,
        )
        .unwrap();
        std::fs::write(r.join("sdk-pin/tree.sha256"), "abc\n").unwrap();
        r
    }
}

/// `cp -R src/. dst` (creates dst).
pub fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    let ok = std::process::Command::new("cp").arg("-R").arg(format!("{}/.", src.display())).arg(dst).status().unwrap();
    assert!(ok.success());
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| is_exec(p) && p.is_file())
}

/// The probe also looks at `/usr/local/bin/claude`, which a test cannot hide. Tests that need "no claude" skip then.
pub fn fixed_claude_present() -> bool {
    is_exec(Path::new("/usr/local/bin/claude"))
}

// ---------------------------------------------------------------------------------------------------------------------
// A fake of the OpenSSH tools (`ssh-keyscan`, `ssh-keygen`) for the management steps: no process, no network.
// ---------------------------------------------------------------------------------------------------------------------

use intely_ssh_trust::knownhosts as kh;
use intely_ssh_trust::{ToolOutput, ToolRunner};
use std::sync::Mutex;
use std::time::Duration;

/// A valid ed25519 key (type, canonical base64) that depends on `seed`.
pub fn ed_key(seed: u8) -> (String, String) {
    let mut blob = vec![0, 0, 0, 11];
    blob.extend_from_slice(b"ssh-ed25519");
    blob.extend_from_slice(&[0, 0, 0, 32]);
    blob.extend((0..32).map(|i| seed.wrapping_add(i)));
    ("ssh-ed25519".into(), kh::b64_encode(&blob, true))
}

/// The first line of a private key file, built from pieces so no source file holds a key block (the secret scan of the release checks).
pub fn begin() -> String {
    ["-----BEGIN OPENSSH ", "PRIVATE KEY-----"].concat()
}

pub fn art() -> String {
    let mut v = vec![format!("+{:-<17}+", "---[ED25519 256]")];
    for _ in 0..9 {
        v.push(format!("|{:<17}|", "   .o+ *"));
    }
    v.push(format!("+{:-<17}+", "----[SHA256]"));
    v.join("\n")
}

/// Answers like the OpenSSH tools do for what the management steps ask. `scan` is what `ssh-keyscan` prints (host column ignored by the code).
pub struct FakeTools {
    pub scan: Mutex<String>,
    pub calls: Mutex<Vec<(String, Vec<String>)>>,
    /// Makes `ssh-keygen -t ed25519` fail.
    pub keygen_fails: Mutex<bool>,
}

impl FakeTools {
    pub fn new(seed: u8) -> Self {
        let (t, b) = ed_key(seed);
        Self { scan: Mutex::new(format!("# comment\nhost {t} {b}\n")), calls: Mutex::new(Vec::new()), keygen_fails: Mutex::new(false) }
    }

    pub fn offer(&self, seed: u8) {
        let (t, b) = ed_key(seed);
        *self.scan.lock().unwrap() = format!("host {t} {b}\n");
    }

    pub fn names(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().map(|(n, a)| format!("{n} {}", a.first().cloned().unwrap_or_default())).collect()
    }
}

impl ToolRunner for FakeTools {
    fn run(&self, program: &Path, args: &[String], _t: Duration) -> std::io::Result<ToolOutput> {
        let name = program.file_name().unwrap().to_string_lossy().into_owned();
        self.calls.lock().unwrap().push((name.clone(), args.to_vec()));
        let ok = |s: String| Ok(ToolOutput { code: Some(0), stdout: s.into_bytes(), ..Default::default() });
        let no = |c: i32| Ok(ToolOutput { code: Some(c), ..Default::default() });
        match (name.as_str(), args.first().map(String::as_str)) {
            ("ssh-keyscan", _) => ok(self.scan.lock().unwrap().clone()),
            ("ssh-keygen", Some("-F")) => {
                let text = std::fs::read_to_string(&args[3]).unwrap_or_default();
                let hit: String = text.lines().filter(|l| l.split(' ').next() == Some(args[1].as_str())).map(|l| format!("{l}\n")).collect();
                if hit.is_empty() {
                    no(1)
                } else {
                    ok(hit)
                }
            }
            ("ssh-keygen", Some("-R")) => {
                let text = std::fs::read_to_string(&args[3]).unwrap_or_default();
                let keep: String = text.lines().filter(|l| l.split(' ').next() != Some(args[1].as_str())).map(|l| format!("{l}\n")).collect();
                std::fs::write(format!("{}.old", args[3]), &text)?;
                std::fs::write(&args[3], keep)?;
                ok(String::new())
            }
            ("ssh-keygen", Some("-l")) => {
                let text = std::fs::read_to_string(&args[3]).unwrap_or_default();
                ok(format!("256 SHA256:fake {}\n{}\n\n", text.split(' ').next().unwrap_or(""), art()))
            }
            ("ssh-keygen", Some("-q")) => {
                if *self.keygen_fails.lock().unwrap() {
                    return Ok(ToolOutput { code: Some(1), stderr: b"Saving key failed: Permission denied".to_vec(), ..Default::default() });
                }
                let file = &args[args.iter().position(|a| a == "-f").unwrap() + 1];
                let comment = &args[args.iter().position(|a| a == "-C").unwrap() + 1];
                let seed = comment.bytes().fold(0u8, |a, b| a.wrapping_mul(31).wrapping_add(b));
                let (t, b) = ed_key(seed);
                std::fs::write(file, format!("{}\nZmFrZQ==\n{}\n", begin(), begin().replace("BEGIN", "END")))?;
                std::fs::write(format!("{file}.pub"), format!("{t} {b} {comment}\n"))?;
                ok(String::new())
            }
            _ => no(2),
        }
    }
}
