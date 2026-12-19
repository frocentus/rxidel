//! Regression checks derived from the open issue tracker of the original
//! Xidel project.  See `docs/project/upstream-issues.md` for the full triage.

use std::process::{Command, Output, Stdio};

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rxidel"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("XIDEL_OPTIONS")
        .spawn()
        .expect("spawn rxidel")
        .wait_with_output()
        .expect("wait for rxidel")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

#[test]
fn issue_124_duplicate_attributes_do_not_break_contains() {
    // Upstream Xidel 0.9.9 regressed `contains(@class, ...)` when an HTML
    // element had duplicate class attributes. rxidel must not raise XPTY0004
    // in auto XPath mode, with --xpath, or for XML input.
    let html =
        "<table class=\"history_table table\" class=\"history_table\"><tr><td>x</td></tr></table>";
    let expression = "count(//table[contains(@class, \"history_table\")])";

    for args in [
        vec![html, "--xpath", expression],
        vec![html, "-e", expression],
        vec!["--input-format", "xml", html, "--xpath", expression],
    ] {
        let out = run_cli(&args);
        assert!(
            out.status.success(),
            "args {:?} failed: {}",
            args,
            stderr(&out)
        );
        assert_eq!(stdout(&out), "1\n", "args {:?}", args);
    }
}
