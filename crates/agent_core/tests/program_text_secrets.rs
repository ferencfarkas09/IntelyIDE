//! `read.never-read` on program text (inline code, heredocs, the text of a script a command runs): a bare name that is secret only by
//! its extension (`line.key`, `event.key`, `props.key`: a property access in code) counts only when no key file of that extension is
//! near the command (its directory, the run folder, one folder below either), and a bare `.key` (what is left of `'a' + '.key'`) always counts. Exact secret names (`.env`, `id_rsa`), names with a folder (`./certs/server.pem`) and home or
//! absolute paths stay judged by their spelling; operands a program opens stay resolved. The verdict is the same in every mode.

mod common;

use common::*;
use intely_agent_core::events::types::DecidedBy;
use intely_agent_core::policy::decide::Decision;
use intely_agent_core::providers::PermissionMode;

/// The property accesses the false positive came from (a React or DOM code base is full of them).
const PROPS: &[&str] = &["line.key", "event.key", "e.key", "props.key", "item.key"];

fn modes() -> [PermissionMode; 5] {
    PermissionMode::ALL
}

/// Every mode is a hard stop by `read.never-read`; returns the reason of the last mode.
fn stopped(fx: &Fx, cmd: &str) -> String {
    let mut reason = String::new();
    for mode in modes() {
        let d = bash(&ctx(fx, mode), cmd);
        assert_eq!((d.decision, d.by, d.rule.as_deref()), (Decision::Deny, DecidedBy::HardStop, Some("read.never-read")), "{mode:?} {cmd}: {}", d.reason);
        reason = d.reason;
    }
    reason
}

/// No mode is a hard stop (whatever the mode then decides: allow or ask).
fn not_stopped(fx: &Fx, cmd: &str) {
    for mode in modes() {
        let d = bash(&ctx(fx, mode), cmd);
        assert_ne!(d.by, DecidedBy::HardStop, "{mode:?} {cmd}: {:?} {}", d.rule, d.reason);
    }
}

fn py_heredoc(code: &str) -> String {
    format!("python3 - <<'EOF'\n{code}\nEOF")
}

fn node_e(code: &str) -> String {
    format!("node -e \"{code}\"")
}

#[test]
fn a_property_access_ending_in_dot_key_is_not_a_secret_file_when_no_such_file_is_there() {
    let fx = mfx();
    for prop in PROPS {
        not_stopped(&fx, &py_heredoc(&format!("import re\np = {prop}\nprint(re.sub('a', 'b', {prop}))")));
        not_stopped(&fx, &node_e(&format!("const x = {{key: 1}}; console.log({prop})")));
        std::fs::write(fx.cwd.join("p1.py"), format!("print({prop})\n")).unwrap();
        not_stopped(&fx, "python3 p1.py");
        std::fs::write(fx.cwd.join("p1.js"), format!("items.map((item) => <Row key={{{prop}}} />)\n")).unwrap();
        not_stopped(&fx, "node p1.js");
    }
    // the commands of the report: `cd` into a folder, then a heredoc; a script run before a type check
    std::fs::create_dir_all(fx.cwd.join("src/modules")).unwrap();
    not_stopped(&fx, &format!("cd src/modules && {}", py_heredoc("import re\np='catalog/domain/type.ts'\nk = line.key")));
    std::fs::write(fx.cwd.join("p1.py"), "for line in lines:\n    print(line.key)\n").unwrap();
    not_stopped(&fx, "python3 p1.py && npx tsc --noEmit 2>&1 | head -20");
    // every extension entry behaves the same
    for name in ["cfg.pem", "a.p8", "b.p12", "c.jks", "d.keystore", "e.pfx"] {
        not_stopped(&fx, &node_e(&format!("console.log({name})")));
    }
}

#[test]
fn the_same_name_is_a_hard_stop_when_a_file_of_that_name_is_in_the_folder() {
    let fx = mfx();
    std::fs::write(fx.cwd.join("line.key"), "-----BEGIN PRIVATE KEY-----\n").unwrap();
    let why = stopped(&fx, &py_heredoc("print(open('line.key').read())"));
    assert!(why.contains("mentions line.key") && why.contains("secret file"), "the reason says where the name came from: {why}");
    stopped(&fx, &node_e("console.log(line.key)"));
    std::fs::write(fx.cwd.join("p1.py"), "print(line.key)\n").unwrap();
    stopped(&fx, "python3 p1.py");
    // a string literal that names an existing key file
    std::fs::write(fx.cwd.join("server.key"), "k").unwrap();
    stopped(&fx, &py_heredoc("data = open('server.key').read()"));
    stopped(&fx, &node_e("require('fs').readFileSync('server.key')"));
    // an extension nobody has a file of is still a property access
    not_stopped(&fx, &node_e("console.log(cfg.pem)"));
    // a different case of the same name (macOS and Windows fold it; the lookup asks the file system)
    std::fs::write(fx.cwd.join("Upper.PEM"), "k").unwrap();
    stopped(&fx, &node_e("console.log(Upper.PEM)"));
}

#[test]
fn operands_exact_names_folders_and_home_paths_stay_judged_as_before() {
    let fx = mfx();
    // an operand the program opens: resolved, a hard stop whether or not the file exists
    stopped(&fx, "cat server.key");
    std::fs::write(fx.cwd.join("server.key"), "k").unwrap();
    stopped(&fx, "cat server.key");
    // judged by spelling, with no file on the disk
    stopped(&fx, "cat ~/.ssh/id_rsa");
    stopped(&fx, &py_heredoc("open('.env').read()"));
    stopped(&fx, &node_e("require('dotenv').config({path: '.env.local'})"));
    stopped(&fx, &py_heredoc("open('./certs/server.pem').read()"));
    stopped(&fx, &node_e("readFileSync('certs/server.pem')"));
    stopped(&fx, &py_heredoc("open('../server.pem').read()"));
    stopped(&fx, &py_heredoc("open('~/.ssh/id_rsa').read()"));
    stopped(&fx, &node_e("readFileSync('/etc/ssl/private/server.key')"));
    stopped(&fx, &py_heredoc("open('id_rsa').read()"));
    stopped(&fx, &py_heredoc("open('id_rsa.key').read()"));
    stopped(&fx, &py_heredoc("open('.env.key').read()"));
    stopped(&fx, &py_heredoc("open('credentials.json').read()"));
    std::fs::write(fx.cwd.join("p2.py"), "open('.npmrc').read()\n").unwrap();
    stopped(&fx, "python3 p2.py");
}

#[test]
fn a_key_file_one_folder_below_the_command_or_the_run_folder_counts() {
    let fx = mfx();
    std::fs::write(fx.cwd.join("sub/line.key"), "k").unwrap();
    // from `sub`, from the run folder (one folder below) and from a sibling folder: the file is near
    stopped(&fx, &format!("cd sub && {}", node_e("console.log(line.key)")));
    stopped(&fx, &format!("cd sub && {}", py_heredoc("print(line.key)")));
    stopped(&fx, &node_e("console.log(line.key)"));
    stopped(&fx, &format!("cd src && {}", node_e("console.log(line.key)")));
    // a program that picks its own folder (`chdir`, `path.join`, `cwd:`) finds the key file of that folder too
    stopped(&fx, &node_e("process.chdir('sub'); console.log(require('fs').readFileSync('x.key'))"));
    stopped(&fx, &node_e("require('fs').readFileSync(require('path').join('sub', 'server.key'))"));
    // two folders below is out of reach of the look: the name stays a property access
    std::fs::create_dir_all(fx.cwd.join("src/modules/deep")).unwrap();
    std::fs::write(fx.cwd.join("src/modules/deep/a.p8"), "k").unwrap();
    not_stopped(&fx, &node_e("console.log(e.p8)"));
}

#[test]
fn what_is_left_of_a_name_built_at_run_time_or_cut_at_a_blank_is_not_a_property_access() {
    let fx = mfx();
    std::fs::write(fx.cwd.join("server.key"), "k").unwrap();
    std::fs::write(fx.cwd.join("a b.p12"), "k").unwrap();
    for ext in ["key", "pem", "p12", "pfx", "jks", "keystore", "p8"] {
        stopped(&fx, &node_e(&format!("console.log(require('fs').readFileSync('server'+'.{ext}','utf8'))")));
        stopped(&fx, &py_heredoc(&format!("n='server'\nprint(open(n+'.{ext}').read())")));
    }
    stopped(&fx, &node_e("for (const f of require('fs').readdirSync('.')) if (f.endsWith('.key')) console.log(f)"));
    stopped(&fx, &py_heredoc("import glob\nfor f in glob.glob('*.key'): print(open(f).read())"));
    // a name with a blank: the fragment after the blank is only the end of it
    stopped(&fx, &node_e("require('fs').readFileSync('a b.p12')"));
    // even without any file there: the fragment is no stem
    let fx2 = mfx();
    stopped(&fx2, &node_e("console.log(['x'].map((n) => n + '.key'))"));
}

#[test]
fn a_symbolic_link_with_a_key_name_counts_even_when_it_points_outside_or_nowhere() {
    let fx = mfx();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("target.txt"), "k").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path().join("target.txt"), fx.cwd.join("x.key")).unwrap();
        stopped(&fx, &node_e("console.log(x.key)"));
        std::os::unix::fs::symlink(outside.path().join("missing.txt"), fx.cwd.join("dangling.key")).unwrap();
        stopped(&fx, &py_heredoc("print(dangling.key)"));
    }
}

#[test]
fn many_names_of_one_extension_cost_one_look() {
    let fx = mfx();
    let names = |n: usize| (0..n).map(|i| format!("row{i}.key")).collect::<Vec<_>>().join(", ");
    not_stopped(&fx, &py_heredoc(&format!("print([{}])", names(300))));
    std::fs::write(fx.cwd.join("many.py"), format!("print([{}])\n", names(300))).unwrap();
    not_stopped(&fx, "python3 many.py");
    // one key file anywhere near makes all of them count
    std::fs::write(fx.cwd.join("zz.key"), "k").unwrap();
    stopped(&fx, &py_heredoc(&format!("print([{}])", names(3))));
}

#[test]
fn an_unknown_folder_still_fails_closed_in_bypass() {
    let fx = mfx();
    // a `cd` to a folder the analyser cannot know: the command is not judged as safe in any mode, and Bypass hard-stops it
    // on its text (a relative name of program text is not looked up anywhere)
    let cmd = format!("cd \"$DIR\" && {}", node_e("console.log(line.key)"));
    for mode in modes() {
        let d = bash(&ctx(&fx, mode), &cmd);
        assert_ne!(d.decision, Decision::Allow, "{mode:?} {cmd}: {:?}", d.rule);
    }
    let d = bash(&ctx(&fx, PermissionMode::Bypass), &cmd);
    assert_eq!((d.decision, d.by), (Decision::Deny, DecidedBy::HardStop), "{:?} {}", d.rule, d.reason);
}

#[test]
fn a_project_with_many_folders_is_looked_at_and_does_not_refuse_every_property_access() {
    let fx = mfx();
    for i in 0..60 {
        std::fs::create_dir_all(fx.cwd.join(format!("pkg{i}"))).unwrap();
    }
    not_stopped(&fx, &node_e("console.log(item.key)"));
    not_stopped(&fx, &py_heredoc("print(row.key)"));
    // the look still reaches every one of them
    std::fs::write(fx.cwd.join("pkg59/server.key"), "k").unwrap();
    stopped(&fx, &node_e("console.log(item.key)"));
}

#[test]
fn a_property_of_an_indexed_called_or_optional_value_is_a_property_access() {
    let fx = mfx();
    const ACCESSES: &[&str] = &[
        "rows[0].key",
        "find(x).key",
        "t.lines[1].key",
        "row?.key",
        "rows[0]?.key",
        "a.find((r) => r.id === ids[0]).key",
        "expect(auto[0].key)",
        "list[i][j].key",
        "ok ? rows[0].key : 0",
        "list.map(r=>r[0].key)",
        "(() => { return rows[0].key; })()",
        "'a' + rows[0].key + 'b'",
    ];
    for access in ACCESSES {
        not_stopped(&fx, &node_e(&format!("console.log({access})")));
        not_stopped(
            &fx,
            &py_heredoc(&format!("s = s.replace(a, 'x')\n# {access})\n")),
        );
        std::fs::write(fx.cwd.join("p1.js"), format!("console.log({access});\n")).unwrap();
        not_stopped(&fx, "node p1.js");
    }
    // (in a file: in `node -e "..."` the shell would run what is between the backticks)
    std::fs::write(fx.cwd.join("p1.js"), "console.log(`${rows[0].key}: ${row?.key}`);\n").unwrap();
    not_stopped(&fx, "node p1.js");
    // like any other bare name, it counts when a key file is near
    std::fs::write(fx.cwd.join("server.key"), "k").unwrap();
    for access in ACCESSES {
        stopped(&fx, &node_e(&format!("console.log({access})")));
    }
}

#[test]
fn patterns_substitutions_and_joined_strings_are_no_property_access() {
    let fx = mfx();
    for code in [
        "open('/etc/ssl/x[0-9].key').read()",
        "glob.glob('/etc/ssl/private/[a-z].key')",
        "os.system('cat /etc/ssl/x[0-9].key | base64')",
        "os.system('cat /etc/ssl/*[0-9].key | base64')",
        "os.system('cat /etc/ssl/serve?.key | base64')",
        "os.system('cat $(echo server).key | base64')",
        "open(names[0] + '.key').read()",
        "open(f'{names[0]}.key').read()",
        "open(name(x)+\".key\").read()",
        "open('id_rsa').read(), rows[0].key",
        // a file pattern in a command line that stands in a string, with no key file near
        "os.system('cd deep/a/b && cat serve?.key x')",
        "os.chdir('deep/a/b'); os.system('cat serve?.key x')",
        "os.system('cd deep/a/b && cat serve[r].key x')",
        "os.system('cd deep/a/b && cat item[0].key x')",
        "os.system('cd deep/a/b && cat [s]erve?.key x')",
        "os.system('cd deep/a/b && cat -n serve?.key x')",
        "os.system('cd deep/a/b && cat <serve?.key >x')",
        "os.system('cd deep/a/b && cat {x,serve?.key}')",
        "os.system('cd deep/a/b && cat ? serve?.key x')",
        "os.system('cd deep/a/b && base64 --input=serve?.key x')",
        "os.system(\"\"\"\ncd deep/a/b\ncat serve?.key x\n\"\"\")",
        "os.system(\"\"\"\ncd deep/a/b\ncat \\\n serve?.key x\n\"\"\")",
        "# don't\nos.system('cat serve?.key x')",
    ] {
        stopped(&fx, &py_heredoc(code));
    }
    for code in ["execSync(`cd deep/a/b && cat serve?.key x`)", "execSync(\"cd deep/a/b && cat item[0].key x\")", "execSync(`\ncat serve?.key x\n`)"] {
        stopped(&fx, &format!("node - <<'EOF'\nconst {{ execSync }} = require('child_process');\n{code}\nEOF"));
    }
    // a group that never opens is not read as an access
    stopped(&fx, &py_heredoc("x = ') .key'; y = ').key )"));
}
