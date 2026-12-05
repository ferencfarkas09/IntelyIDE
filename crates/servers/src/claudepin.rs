//! The Claude CLI on a server, from the IDE's own pin (`claude-pin/`, like `sdk-pin/`) instead of whatever the registry serves today.
//!
//! The pin is a `package.json` with one exact version and an npm lock file that names every tarball with its sha512. The server installs
//! it with `npm ci --ignore-scripts` (no install script of any package runs; the native binary comes in the platform package that npm picks
//! by os, cpu and libc), links `bin/claude` to that binary and checks that `claude --version` says the pinned version before the install
//! is moved into place. Only then does `~/.intely/claude` point at it, with one atomic switch.
//!
//! IntelyIDE does not ship the CLI: it ships the pin (the names and hashes), the server downloads from `registry.npmjs.org`.

use crate::cfg::{valid_version, ServerCfg};
use crate::quote::{sh_quote, sh_quote_path_for_remote};
use crate::ssh::{tail, Ssh};
use std::path::Path;
use std::time::Duration;

/// The folder of the pin below the resources folder (and below `sidecar/` in the source tree).
pub const PIN_DIR: &str = "claude-pin";
/// The package whose exact version is pinned.
pub const PACKAGE: &str = "@anthropic-ai/claude-code";
const T_LONG: Duration = Duration::from_secs(900);

/// What went wrong, for the step that calls this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinError {
    pub message: String,
    pub tail: String,
}

fn err(message: impl Into<String>, t: &str) -> PinError {
    PinError {
        message: message.into(),
        tail: tail(t),
    }
}

/// The pinned version of `<resources>/claude-pin`: one exact `x.y.z` in `package.json` that the lock file's root and package entry agree on.
pub fn read_pin(resources_dir: &Path) -> Result<String, PinError> {
    let dir = resources_dir.join(PIN_DIR);
    let read = |f: &str| -> Result<serde_json::Value, PinError> {
        let t = std::fs::read_to_string(dir.join(f))
            .map_err(|e| err(format!("{PIN_DIR}/{f} cannot be read: {e}"), ""))?;
        serde_json::from_str(&t).map_err(|e| err(format!("{PIN_DIR}/{f} is not JSON: {e}"), ""))
    };
    let (pkg, lock) = (read("package.json")?, read("package-lock.json")?);
    let v = pkg["dependencies"][PACKAGE]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let exact = !v.is_empty()
        && v.split('.').count() == 3
        && v.split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !exact || !valid_version(&v) {
        return Err(err(
            format!("{PIN_DIR}/package.json does not pin one exact version of {PACKAGE}"),
            &v,
        ));
    }
    let locked = lock["packages"][format!("node_modules/{PACKAGE}")]["version"]
        .as_str()
        .unwrap_or_default();
    if locked != v || lock["packages"][""]["dependencies"][PACKAGE].as_str() != Some(v.as_str()) {
        return Err(err(
            format!("{PIN_DIR}/package-lock.json does not lock {PACKAGE} {v}"),
            locked,
        ));
    }
    Ok(v)
}

/// A shell function that replaces the symlink `$2` by one that points at `$1` in one `rename`, so a reader sees the old or the new target and
/// never none. GNU `mv -T`, or BSD `mv -h`.
pub(crate) const SWAP_LINK: &str = r#"swap_link() { t="$1"; l="$2"; tmp="$l.new.$$"; rm -f "$tmp"; ln -s "$t" "$tmp" && { mv -T "$tmp" "$l" 2>/dev/null || mv -fh "$tmp" "$l"; }; }
"#;

fn node_dir_of(node: &str) -> &str {
    node.rsplit_once('/').map_or("", |(d, _)| d)
}

/// The install script. `version` is the pinned version (checked against `claude --version`). The source files are in `~/.intely/claude-src`.
pub fn install_script(node: &str, version: &str) -> String {
    let (v, nd) = (
        sh_quote(version),
        sh_quote_path_for_remote(node_dir_of(node)),
    );
    format!(
        r#"set -eu
PATH={nd}:"$PATH"; export PATH
{SWAP_LINK}d="$HOME/.intely"; v={v}
src="$d/claude-src"; dst="$d/claude-$v"
[ "$(uname -s)" = Linux ] || {{ echo "the pinned Claude Code install supports Linux servers; install Claude Code yourself on this one" >&2; exit 16; }}
case "$(uname -m)" in x86_64|amd64) a=x64;; aarch64|arm64) a=arm64;; *) echo "no pinned Claude Code binary for $(uname -m)" >&2; exit 15;; esac
l=glibc; sfx=""
if ldd --version 2>&1 </dev/null | grep -qi musl; then l=musl; sfx=-musl; fi
[ -f "$src/package.json" ] && [ -f "$src/package-lock.json" ] || {{ echo "the pin files were not uploaded" >&2; exit 14; }}
rm -rf "$dst.tmp"; mkdir -p "$dst.tmp"
cp "$src/package.json" "$src/package-lock.json" "$dst.tmp/"
cd "$dst.tmp"
npm ci --ignore-scripts --no-audit --no-fund --os=linux --cpu="$a" --libc="$l" </dev/null
bin="node_modules/@anthropic-ai/claude-code-linux-$a$sfx/claude"
[ -x "$bin" ] || {{ echo "the platform package $bin has no claude binary" >&2; exit 17; }}
mkdir -p bin; ln -s "../$bin" bin/claude
out=$("$dst.tmp/bin/claude" --version </dev/null 2>&1) || {{ echo "claude --version failed: $out" >&2; exit 18; }}
case "$out" in *"$v"*) ;; *) echo "claude --version said '$out', not the pinned $v" >&2; exit 19;; esac
cd "$d"
rm -rf "$dst"; mv "$dst.tmp" "$dst"
if [ -e claude ] && [ ! -L claude ]; then rm -rf claude.old; mv claude claude.old; fi
swap_link "claude-$v" "$d/claude"
rm -rf "$src"
"$d/claude/bin/claude" --version </dev/null
"#
    )
}

/// Uploads the pin files and runs the install. Returns the first line of `claude --version`.
pub fn install(
    ssh: &Ssh,
    cfg: &ServerCfg,
    resources_dir: &Path,
    node: &str,
) -> Result<String, PinError> {
    let version = read_pin(resources_dir)?;
    let src = sh_quote_path_for_remote("~/.intely/claude-src");
    let prep = ssh
        .exec(
            cfg,
            &format!("set -eu\nrm -rf {src}\nmkdir -p {src}\n"),
            Duration::from_secs(60),
        )
        .map_err(|e| err(e.to_string(), &e.detail))?;
    if !prep.success() {
        return Err(err(
            "cannot prepare the folder for the pin files on the server",
            &prep.stderr,
        ));
    }
    ssh.push_tar(
        cfg,
        &resources_dir.join(PIN_DIR),
        &["package.json", "package-lock.json"],
        "~/.intely/claude-src",
        Duration::from_secs(60),
    )
    .map_err(|e| err(e.to_string(), &e.detail))?;
    let out = ssh
        .exec(cfg, &install_script(node, &version), T_LONG)
        .map_err(|e| err(e.to_string(), &e.detail))?;
    if !out.success() {
        let both = format!("{}\n{}", out.stderr, out.stdout_text());
        return Err(err(
            format!(
                "installing Claude Code {version} failed (exit {})",
                out.code
            ),
            &both,
        ));
    }
    Ok(out
        .stdout_text()
        .lines()
        .last()
        .unwrap_or_default()
        .trim()
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin_dir(version: &str, locked: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(PIN_DIR);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(
            p.join("package.json"),
            format!(r#"{{"dependencies":{{"{PACKAGE}":"{version}"}}}}"#),
        )
        .unwrap();
        std::fs::write(
            p.join("package-lock.json"),
            format!(r#"{{"packages":{{"":{{"dependencies":{{"{PACKAGE}":"{locked}"}}}},"node_modules/{PACKAGE}":{{"version":"{locked}"}}}}}}"#),
        )
        .unwrap();
        d
    }

    #[test]
    fn the_pin_must_be_one_exact_version_that_the_lock_agrees_with() {
        assert_eq!(
            read_pin(pin_dir("2.1.332", "2.1.332").path()).unwrap(),
            "2.1.332"
        );
        for (v, l) in [
            ("^2.1.332", "2.1.332"),
            ("latest", "latest"),
            ("2.1", "2.1"),
            ("2.1.332", "2.1.333"),
            ("2.1.332 ", "2.1.332 "),
            ("", ""),
        ] {
            assert!(read_pin(pin_dir(v, l).path()).is_err(), "{v} {l}");
        }
        assert!(read_pin(tempfile::tempdir().unwrap().path()).is_err());
    }

    #[test]
    fn the_source_tree_pin_is_valid() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sidecar");
        let v = read_pin(&root).expect("sidecar/claude-pin is a valid pin");
        assert!(v.split('.').count() == 3);
    }

    #[test]
    fn the_script_runs_no_install_script_uses_the_lock_and_checks_the_version_before_the_switch() {
        let s = install_script("/home/me/.intely/node/bin/node", "2.1.332");
        assert!(s.contains("npm ci --ignore-scripts"));
        assert!(!s.contains("npm install") && !s.contains("sudo") && !s.contains("@latest"));
        assert!(s.contains("v='2.1.332'"));
        let (check, switch) = (
            s.find("not the pinned").unwrap(),
            s.find("swap_link \"claude-$v\"").unwrap(),
        );
        assert!(check < switch);
        assert!(s.find("mv \"$dst.tmp\" \"$dst\"").unwrap() > check);
        assert!(s.contains("/home/me/.intely/node/bin"));
    }

    /// A stub `npm ci` that lays out the platform packages, the "binary" of which prints `says`.
    #[cfg(target_os = "linux")]
    fn npm_stub(says: &str) -> String {
        format!(
            "case \"$*\" in *--ignore-scripts*) ;; *) echo 'no --ignore-scripts' >&2; exit 5;; esac\nfor a in x64 arm64; do mkdir -p node_modules/@anthropic-ai/claude-code-linux-$a; printf '#!/bin/sh\\necho \"{says} (Claude Code)\"\\n' > node_modules/@anthropic-ai/claude-code-linux-$a/claude; chmod +x node_modules/@anthropic-ai/claude-code-linux-$a/claude; done"
        )
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn it_installs_with_a_stub_npm_and_switches_the_link_only_after_the_version_matches() {
        use crate::testkit::*;
        let res = pin_dir("2.1.332", "2.1.332");
        let f = Fake::new();
        f.stub("npm", &npm_stub("2.1.332"));
        let said = install(&f.ssh, &f.cfg, res.path(), "/usr/bin/node").unwrap();
        assert!(said.contains("2.1.332"), "{said}");
        assert!(f.home.join(".intely/claude/bin/claude").exists());
        assert!(f.home.join(".intely/claude-2.1.332/bin/claude").exists());
        assert!(!f.home.join(".intely/claude-src").exists());
        // a binary that says another version is refused and nothing is switched or left half installed
        let g = Fake::new();
        g.stub("npm", &npm_stub("9.9.9"));
        let e = install(&g.ssh, &g.cfg, res.path(), "/usr/bin/node").unwrap_err();
        assert!(e.tail.contains("not the pinned"), "{e:?}");
        assert!(!g.home.join(".intely/claude").exists());
        assert!(!g.home.join(".intely/claude-2.1.332").exists());
    }
}
