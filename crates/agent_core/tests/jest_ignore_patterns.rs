//! `--testPathIgnorePatterns "/.claude/"`: the values of Jest's ignore options are patterns of paths to leave out, not files. In the
//! spelling `/name/` they name a folder at the root of the file system when read as a path, so a test run that leaves the worktrees of
//! Claude Code out was refused in every mode (`fs.protected-arg`, or "outside the run's folders"). Everything else stays judged as a file.

mod common;

use common::*;
use intely_agent_core::events::types::DecidedBy;
use intely_agent_core::policy::decide::Decision;
use intely_agent_core::providers::PermissionMode;

fn world() -> Fx {
    let fx = mfx();
    std::fs::create_dir_all(fx.cwd.join("node_modules/jest/bin")).unwrap();
    std::fs::create_dir_all(fx.cwd.join("node_modules/.bin")).unwrap();
    std::fs::create_dir_all(fx.cwd.join(".claude")).unwrap();
    std::fs::write(
        fx.cwd.join("node_modules/jest/bin/jest.js"),
        "console.log('jest');\n",
    )
    .unwrap();
    std::fs::write(fx.cwd.join("src/a.test.js"), "test('a', () => {});\n").unwrap();
    fx
}

#[test]
fn the_ignore_patterns_of_jest_are_not_files() {
    let fx = world();
    for cmd in [
        r#"npx jest --testPathIgnorePatterns "/.claude/" "/node_modules/" -- src/a.test.js"#,
        r#"npx jest src/a.test.js --testPathIgnorePatterns '/.claude/' --silent --noStackTrace 2>&1 | tail -n 40"#,
        r#"npx jest --modulePathIgnorePatterns=/.claude/ src/a.test.js"#,
        r#"npx jest --test-path-ignore-patterns /.git/ /.claude/ --silent src/a.test.js"#,
        r#"node node_modules/jest/bin/jest.js --testPathIgnorePatterns "/.claude/" "/node_modules/" --testPathPattern "src/a""#,
    ] {
        for mode in PermissionMode::ALL {
            let d = bash(&ctx(&fx, mode), cmd);
            assert_ne!(
                d.by,
                DecidedBy::HardStop,
                "{mode:?} {cmd}: {:?} {}",
                d.rule,
                d.reason
            );
            assert_ne!(
                d.rule.as_deref(),
                Some("exec.auto.outside-jail"),
                "{mode:?} {cmd}: {}",
                d.reason
            );
        }
    }
}

#[test]
fn any_other_shape_option_or_program_is_still_refused() {
    let fx = world();
    let own = fx.cwd.join(".claude").display().to_string();
    for cmd in [
        // not an ignore pattern: a file or folder of the project
        "npx jest --testPathIgnorePatterns .claude/settings.json".to_string(),
        "npx jest --testPathIgnorePatterns .claude".to_string(),
        format!("npx jest --testPathIgnorePatterns {own}/"),
        // another option, and the words after the next option
        "npx jest --outputFile /.claude/".to_string(),
        "npx jest --testPathIgnorePatterns /node_modules/ --outputFile .claude/settings.json"
            .to_string(),
        "npx jest --testPathIgnorePatterns /node_modules/ --outputFile /.claude/".to_string(),
        "npx jest --testPathIgnorePatterns /node_modules/ -- .git/config".to_string(),
        // another program with the same words
        "node build.js --testPathIgnorePatterns /.claude/".to_string(),
        "python3 x.py --testPathIgnorePatterns /.claude/".to_string(),
        "rm -rf --testPathIgnorePatterns /.claude/".to_string(),
        "node tools/jest.js --testPathIgnorePatterns /.claude/".to_string(),
    ] {
        for mode in PermissionMode::ALL {
            let d = bash(&ctx(&fx, mode), &cmd);
            assert_eq!(
                (d.decision, d.by),
                (Decision::Deny, DecidedBy::HardStop),
                "{mode:?} {cmd}: {:?} {}",
                d.rule,
                d.reason
            );
        }
    }
}
