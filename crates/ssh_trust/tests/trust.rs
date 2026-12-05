//! The trust helpers on their own, with a fake runner for `ssh-keyscan` / `ssh-keygen` (no network, no OpenSSH needed).

use intely_ssh_trust::askpass::{self, AskpassKind, FifoOutcome};
use intely_ssh_trust::knownhosts::{self as kh, HostKeyStatus};
use intely_ssh_trust::{Class, ToolOutput, ToolRunner, Tools};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn ed_key(seed: u8) -> (String, String) {
    let mut blob = vec![0, 0, 0, 11];
    blob.extend_from_slice(b"ssh-ed25519");
    blob.extend_from_slice(&[0, 0, 0, 32]);
    blob.extend((0..32).map(|i| seed.wrapping_add(i)));
    ("ssh-ed25519".into(), kh::b64_encode(&blob, true))
}

/// Answers `ssh-keyscan` with `scan` and `ssh-keygen -F` with the lines of the file it is asked about (a plain read).
struct Fake {
    scan: String,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl ToolRunner for Fake {
    fn run(&self, program: &Path, args: &[String], _t: Duration) -> std::io::Result<ToolOutput> {
        let name = program.file_name().unwrap().to_string_lossy().into_owned();
        self.calls
            .lock()
            .unwrap()
            .push((name.clone(), args.to_vec()));
        let ok = |s: String| {
            Ok(ToolOutput {
                code: Some(0),
                stdout: s.into_bytes(),
                ..Default::default()
            })
        };
        match name.as_str() {
            "ssh-keyscan" => ok(self.scan.clone()),
            "ssh-keygen" if args[0] == "-F" => {
                let f = &args[3];
                let text = std::fs::read_to_string(f).unwrap_or_default();
                let pat = &args[1];
                let hit: String = text
                    .lines()
                    .filter(|l| l.split(' ').next() == Some(pat.as_str()))
                    .map(|l| format!("{l}\n"))
                    .collect();
                if hit.is_empty() {
                    Ok(ToolOutput {
                        code: Some(1),
                        ..Default::default()
                    })
                } else {
                    ok(hit)
                }
            }
            "ssh-keygen" => {
                // -R: drop the lines of the pattern
                let f = &args[3];
                let text = std::fs::read_to_string(f).unwrap_or_default();
                let kept: String = text
                    .lines()
                    .filter(|l| l.split(' ').next() != Some(args[1].as_str()))
                    .map(|l| format!("{l}\n"))
                    .collect();
                std::fs::write(f, kept).unwrap();
                ok(String::new())
            }
            _ => Err(std::io::Error::other("unknown tool")),
        }
    }
}

fn fake_with(key: &(String, String), host: &str) -> Fake {
    Fake {
        scan: format!("{host} {} {}\n", key.0, key.1),
        calls: Mutex::new(Vec::new()),
    }
}

fn tools() -> Tools<'static> {
    Tools {
        keyscan: Path::new("/x/ssh-keyscan"),
        keygen: Path::new("/x/ssh-keygen"),
    }
}

#[test]
fn an_unknown_key_is_trusted_only_by_its_fingerprint_and_the_line_is_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("kh");
    let key = ed_key(1);
    let fp = kh::parse_key(&key.0, &key.1).unwrap().fingerprint;
    // the scan carries a wildcard host column and a marker: neither may reach the file
    let r = Fake {
        scan: format!(
            "* {} {}\n@cert-authority * {} {}\n",
            key.0, key.1, key.0, key.1
        ),
        calls: Mutex::new(Vec::new()),
    };
    kh::trust_host_key(
        &r,
        tools(),
        "h.example.com",
        22,
        &fp,
        &app,
        std::slice::from_ref(&app),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&app).unwrap(),
        format!("h.example.com {} {}\n", key.0, key.1)
    );
    // a fingerprint the server does not offer
    let other = kh::parse_key(&ed_key(9).0, &ed_key(9).1)
        .unwrap()
        .fingerprint;
    let e = kh::trust_host_key(
        &r,
        tools(),
        "h2.example.com",
        22,
        &other,
        &app,
        std::slice::from_ref(&app),
    )
    .unwrap_err();
    assert_eq!(e.diag, "tunnel.hostKeyChanged");
    assert_eq!(e.class, Class::HostKey);
}

#[test]
fn a_changed_key_has_no_trust_path_and_forget_is_the_only_way_out() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("kh");
    let old = ed_key(1);
    let new = ed_key(2);
    std::fs::write(
        &app,
        kh::known_hosts_line("h.example.com", 22, &old.0, &old.1).unwrap(),
    )
    .unwrap();
    let fp_new = kh::parse_key(&new.0, &new.1).unwrap().fingerprint;
    let r = fake_with(&new, "h.example.com");
    let e = kh::trust_host_key(
        &r,
        tools(),
        "h.example.com",
        22,
        &fp_new,
        &app,
        std::slice::from_ref(&app),
    )
    .unwrap_err();
    assert_eq!(e.diag, "tunnel.hostKeyChanged");
    assert!(e.message.contains("forget"), "{e}");
    assert_eq!(
        std::fs::read_to_string(&app).unwrap().lines().count(),
        1,
        "nothing was appended"
    );
    let done = kh::forget_host_key(&r, tools(), "h.example.com", 22, &app).unwrap();
    assert_eq!(done.old.len(), 1);
    assert_eq!(done.current, vec![fp_new.clone()]);
    kh::trust_host_key(
        &r,
        tools(),
        "h.example.com",
        22,
        &fp_new,
        &app,
        std::slice::from_ref(&app),
    )
    .unwrap();
}

#[test]
fn hostile_targets_never_reach_a_tool() {
    let r = fake_with(&ed_key(1), "h");
    let fp = kh::parse_key(&ed_key(1).0, &ed_key(1).1)
        .unwrap()
        .fingerprint;
    for host in [
        "",
        "-oProxyCommand=x",
        "a b",
        "a\nb",
        "a;b",
        "*",
        "[::1]",
        "h/../x",
        &"h".repeat(254),
    ] {
        assert!(
            kh::scan_host_key(&r, tools(), host, 22).is_err(),
            "{host:?}"
        );
        assert!(
            kh::trust_host_key(
                &r,
                tools(),
                host,
                22,
                &fp,
                Path::new("/nonexistent/kh"),
                &[]
            )
            .is_err(),
            "{host:?}"
        );
        assert!(
            kh::forget_host_key(&r, tools(), host, 22, Path::new("/nonexistent/kh")).is_err(),
            "{host:?}"
        );
        assert!(
            kh::known_hosts_line(host, 22, &ed_key(1).0, &ed_key(1).1).is_err(),
            "{host:?}"
        );
    }
    assert!(kh::scan_host_key(&r, tools(), "h", 0).is_err());
    assert!(
        r.calls.lock().unwrap().is_empty(),
        "a tool was started for a hostile target"
    );
}

#[test]
fn the_scan_arguments_end_with_the_separator_and_the_host() {
    let r = fake_with(&ed_key(1), "h");
    kh::scan_host_key(&r, tools(), "h.example.com", 2222).unwrap();
    let calls = r.calls.lock().unwrap();
    let args = &calls[0].1;
    assert_eq!(&args[args.len() - 2..], ["--", "h.example.com"]);
    assert!(args.contains(&"2222".to_string()));
}

#[test]
fn the_app_file_is_capped_and_a_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("kh");
    let key = ed_key(1);
    let fp = kh::parse_key(&key.0, &key.1).unwrap().fingerprint;
    let line = kh::known_hosts_line("a.example.com", 22, &key.0, &key.1).unwrap();
    std::fs::write(&app, line.repeat(kh::MAX_ENTRIES)).unwrap();
    let r = fake_with(&key, "h");
    assert!(kh::trust_host_key(&r, tools(), "b.example.com", 22, &fp, &app, &[]).is_err());
    #[cfg(unix)]
    {
        let target = dir.path().join("elsewhere");
        std::fs::write(&target, "").unwrap();
        let link: PathBuf = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(kh::trust_host_key(&r, tools(), "c.example.com", 22, &fp, &link, &[]).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "");
    }
}

#[test]
fn status_rules() {
    let a = kh::parse_key(&ed_key(1).0, &ed_key(1).1).unwrap();
    let b = kh::parse_key(&ed_key(2).0, &ed_key(2).1).unwrap();
    assert_eq!(
        kh::classify_status(&[], std::slice::from_ref(&a)),
        HostKeyStatus::Unknown
    );
    assert_eq!(
        kh::classify_status(std::slice::from_ref(&a), std::slice::from_ref(&a)),
        HostKeyStatus::Known
    );
    assert_eq!(kh::classify_status(&[b], &[a]), HostKeyStatus::Changed);
    assert!(kh::trust_allowed(HostKeyStatus::Unknown));
    assert!(!kh::trust_allowed(HostKeyStatus::Changed));
}

#[cfg(unix)]
#[test]
fn the_askpass_helper_releases_the_secret_only_for_the_exact_prompt() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let setup = askpass::install(
        dir.path(),
        &AskpassKind::KeyPassphrase {
            key_path: "/k/id".into(),
        },
    )
    .unwrap();
    assert!(
        askpass::install(
            dir.path(),
            &AskpassKind::KeyPassphrase {
                key_path: "/k/id".into()
            }
        )
        .is_err(),
        "at most one FIFO"
    );
    let writer = askpass::spawn_writer(
        setup.fifo_path(),
        "s3cret",
        Duration::from_secs(5),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let run = |prompt: &str| {
        let mut c = std::process::Command::new(setup.script_path());
        c.arg(prompt).env_clear();
        for (k, v) in setup.env() {
            c.env(k, v);
        }
        c.output().unwrap()
    };
    let wrong = run("Enter passphrase for key '/k/id': extra");
    assert!(
        !wrong.status.success() && wrong.stdout.is_empty(),
        "a prompt that merely starts like the expected one gets nothing"
    );
    let ok = run(&askpass::key_passphrase_prompt("/k/id"));
    assert_eq!(String::from_utf8_lossy(&ok.stdout), "s3cret");
    assert_eq!(writer.join().unwrap(), FifoOutcome::Delivered);
    assert!(!setup.fifo_path().exists());
    askpass::remove(&setup);
    assert!(!setup.script_path().exists());
}

#[test]
fn secrets_that_ssh_cannot_read_are_refused() {
    for bad in ["", "a\nb", "a\rb", "a\0b", &"x".repeat(1001)] {
        assert!(askpass::check_secret(bad).is_err(), "{bad:?}");
    }
    assert!(askpass::check_secret(&"x".repeat(1000)).is_ok());
}

#[test]
fn a_path_is_given_to_ssh_quoted_and_with_tokens_escaped() {
    use intely_ssh_trust::{pct, quoted_path};
    assert_eq!(pct("/d/%d/%h/100%"), "/d/%%d/%%h/100%%");
    assert_eq!(quoted_path(Path::new("/data dir/%d %x/kh")).unwrap(), "\"/data dir/%%d %%x/kh\"");
    for bad in ["rel/kh", "~/kh", "/a\"b", "/a'b", "/a\\b", "/a\nb", "/a\rb", "/a\0b", "/a\u{7f}b", ""] {
        assert!(quoted_path(Path::new(bad)).is_err(), "{bad:?}");
    }
}

// ---- M1b additions ---------------------------------------------------------------------------------------------------

#[test]
fn quoted_path_takes_unix_and_windows_drive_paths_and_nothing_else() {
    use intely_ssh_trust::quoted_path;
    let q = |s: &str| quoted_path(Path::new(s)).map_err(|e| e.message);
    assert_eq!(q("/data/servers_known_hosts").unwrap(), "\"/data/servers_known_hosts\"");
    assert_eq!(q("/d/%d x/kh").unwrap(), "\"/d/%%d x/kh\"");
    // Windows: forward slashes, so no backslash is left for ssh_config to read as an escape
    assert_eq!(q("C:\\Users\\me\\AppData\\Roaming\\IntelyIDE\\kh").unwrap(), "\"C:/Users/me/AppData/Roaming/IntelyIDE/kh\"");
    assert_eq!(q("d:/x y/kh").unwrap(), "\"d:/x y/kh\"");
    for bad in ["\\\\server\\share\\kh", "C:kh", "C:", "rel/kh", "~/kh", "/d/a\"b", "/d/a'b", "/d/a\\b", "/d/a\nb", "/d/a\0b", "C:\\a\"b", "C:\\a\tb", ""] {
        assert!(q(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn the_app_file_is_read_without_a_process() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("kh");
    let (t1, b1) = ed_key(1);
    let (t2, b2) = ed_key(2);
    let l1 = kh::known_hosts_line("build.example.test", 22, &t1, &b1).unwrap();
    let l2 = kh::known_hosts_line("build.example.test", 2222, &t2, &b2).unwrap();
    // a hostile or foreign line is ignored: wildcard, marker, hashed name, a key whose blob does not match its type
    let junk = format!("* {t1} {b1}\n@cert-authority build.example.test {t1} {b1}\n|1|abc|def {t1} {b1}\nbuild.example.test ssh-rsa {b1}\n");
    std::fs::write(&f, format!("{junk}{l1}{l2}")).unwrap();
    let a = kh::read_app_entries(&f, "build.example.test", 22);
    assert_eq!(a.len(), 1);
    assert_eq!(a[0], kh::parse_key(&t1, &b1).unwrap());
    let b = kh::read_app_entries(&f, "BUILD.example.test", 2222);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].fingerprint, kh::parse_key(&t2, &b2).unwrap().fingerprint);
    assert!(kh::read_app_entries(&f, "other.example.test", 22).is_empty());
    assert!(kh::read_app_entries(&dir.path().join("missing"), "build.example.test", 22).is_empty());
    assert!(kh::read_app_entries(&f, "-oProxyCommand=x", 22).is_empty());
}

fn box_of(row: &str) -> Vec<String> {
    // the shape OpenSSH prints: 17 columns in a frame, 9 rows
    let mut v = vec![format!("+{:-<17}+", "---[ED25519 256]")];
    for _ in 0..9 {
        v.push(format!("|{row:<17}|"));
    }
    v.push(format!("+{:-<17}+", "----[SHA256]"));
    v
}

#[test]
fn randomart_is_taken_only_when_it_is_a_clean_box() {
    let v = box_of("   .o+ *");
    let text = format!("256 SHA256:x host (ED25519)\n{}\n\n", v.join("\n"));
    let got = kh::parse_randomart(&text).unwrap();
    assert_eq!(got.lines().count(), 11);
    assert_eq!(got.lines().next().unwrap(), v[0]);
    // hostile or malformed: no picture, a control character, a longer row, too few rows
    assert!(kh::parse_randomart("no picture").is_none());
    assert!(kh::parse_randomart(&format!("{}\n", box_of("\u{1b}[31mred").join("\n"))).is_none());
    let mut long = box_of("a");
    long[3].push('x');
    assert!(kh::parse_randomart(&long.join("\n")).is_none());
    assert!(kh::parse_randomart(&box_of("a")[..9].join("\n")).is_none());
}

#[test]
fn a_public_key_line_has_a_fingerprint_and_keygen_args_are_checked() {
    let (t, b) = ed_key(7);
    let line = format!("{t} {b} intelyide-big");
    let k = kh::public_key_fingerprint(&line).unwrap();
    assert!(k.fingerprint.starts_with("SHA256:") && k.fingerprint.len() == 7 + 43);
    assert!(kh::public_key_fingerprint("junk").is_none());
    assert!(kh::public_key_fingerprint(&format!("{t} !!!!")).is_none());
    let a = kh::keygen_args(Path::new("/s/keys/big/id_ed25519"), "intelyide-big").unwrap();
    assert_eq!(a, ["-q", "-t", "ed25519", "-N", "", "-C", "intelyide-big", "-f", "/s/keys/big/id_ed25519"]);
    assert!(kh::keygen_args(Path::new("/s/k"), "-oX").is_err());
    assert!(kh::keygen_args(Path::new("/s/k"), "a b").is_err());
    assert!(kh::keygen_args(Path::new("-f"), "ok").is_err());
    assert!(kh::keygen_args(Path::new("/s/k\n"), "ok").is_err());
}
