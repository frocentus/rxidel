//! Compatibility test suite converted from the upstream Xidel shell tests.
//!
//! The data in `support/upstream_cases.rs` is generated from
//! `tests/tests.sh` and `tests/tests-file-module.sh` of deep-soft/xidel.  Each
//! case names a fixture in `tests/upstream_corpus/tests/output`.  The shell
//! runner's semantics are reproduced here:
//!
//! * stdout is compared with the fixture using CRLF-insensitive comparison;
//! * stderr and the process exit code are ignored (upstream redirects stderr to
//!   `/dev/null` and only compares stdout);
//! * echo-pipe input and `< file` stdin redirection are reproduced;
//! * environment assignments and exports are applied to the child process.
//!
//! Local, network-dependent and file-module cases are all executed. Network
//! cases are redirected to a loopback HTTP mock; file-module cases use a
//! configurable temporary directory and portable path/separator expectations.
//! Known incompatibilities are listed in `tools/known_gaps*.json`.  They are
//! still executed so the report measures the real compatibility rate. A known
//! gap that starts matching is reported as fixed and fails the test, prompting
//! an update of the known-gap list.

#[path = "support/upstream_cases.rs"]
mod upstream_cases;
#[path = "support/upstream_mock.rs"]
mod upstream_mock;

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use upstream_cases::{Case, CaseClass, StdinSpec, CASES, UPSTREAM_COMMIT};
use upstream_mock::MockServer;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

fn corpus_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("upstream_corpus")
}

fn fixture_path(case: &Case) -> PathBuf {
    corpus_root()
        .join("tests")
        .join("output")
        .join(case.name)
}

fn report_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("upstream-compat-report.md")
}

fn normalize_crlf(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'\r' && (i + 1 == data.len() || data[i + 1] == b'\n') {
            i += 1;
            continue;
        }
        out.push(data[i]);
        i += 1;
    }
    out
}

struct Execution {
    stdout: Vec<u8>,
    stderr: String,
    status: Option<i32>,
    error: Option<String>,
}

fn finish_child(child: Result<std::process::Child, std::io::Error>) -> Execution {
    let child = match child {
        Ok(child) => child,
        Err(error) => {
            return Execution {
                stdout: Vec::new(),
                stderr: String::new(),
                status: None,
                error: Some(format!("cannot start binary: {}", error)),
            }
        }
    };
    match child.wait_with_output() {
        Ok(output) => Execution {
            stdout: output.stdout,
            stderr: String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n"),
            status: output.status.code(),
            error: None,
        },
        Err(error) => Execution {
            stdout: Vec::new(),
            stderr: String::new(),
            status: None,
            error: Some(format!("cannot wait for binary: {}", error)),
        },
    }
}

fn execute_case(case: &Case, args: &[String], env: &[(String, String)]) -> Execution {
    let root = corpus_root();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rxidel"));
    command.args(args);
    command.current_dir(&root);
    command.env_remove("XIDEL_OPTIONS");
    for (name, value) in env {
        command.env(name, value);
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());

    match case.stdin {
        StdinSpec::None => {
            command.stdin(Stdio::null());
            finish_child(command.spawn())
        }
        StdinSpec::File(relative) => match File::open(root.join(relative)) {
            Ok(file) => {
                command.stdin(Stdio::from(file));
                finish_child(command.spawn())
            }
            Err(error) => Execution {
                stdout: Vec::new(),
                stderr: String::new(),
                status: None,
                error: Some(format!("cannot open stdin file `{}`: {}", relative, error)),
            },
        },
        StdinSpec::Text(text) => {
            command.stdin(Stdio::piped());
            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(error) => {
                    return Execution {
                        stdout: Vec::new(),
                        stderr: String::new(),
                        status: None,
                        error: Some(format!("cannot start binary: {}", error)),
                    }
                }
            };
            if let Some(mut stdin) = child.stdin.take() {
                if let Err(error) = stdin.write_all(text.as_bytes()) {
                    return Execution {
                        stdout: Vec::new(),
                        stderr: String::new(),
                        status: None,
                        error: Some(format!("cannot write piped stdin: {}", error)),
                    };
                }
            }
            match child.wait_with_output() {
                Ok(output) => Execution {
                    stdout: output.stdout,
                    stderr: String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n"),
                    status: output.status.code(),
                    error: None,
                },
                Err(error) => Execution {
                    stdout: Vec::new(),
                    stderr: String::new(),
                    status: None,
                    error: Some(format!("cannot wait for binary: {}", error)),
                },
            }
        }
    }
}

fn text_preview(bytes: &[u8], max_lines: usize) -> String {
    let text = String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let truncated = lines.len() > max_lines;
    let mut out = lines
        .into_iter()
        .take(max_lines)
        .collect::<Vec<_>>()
        .join("\n");
    if truncated {
        out.push_str("\n... (truncated)");
    }
    if out.is_empty() {
        out.push_str("<empty>");
    }
    out
}

fn diff_preview(expected: &[u8], actual: &[u8]) -> String {
    let expected_text = String::from_utf8_lossy(expected).replace("\r\n", "\n");
    let actual_text = String::from_utf8_lossy(actual).replace("\r\n", "\n");
    let expected_lines: Vec<&str> = expected_text.lines().collect();
    let actual_lines: Vec<&str> = actual_text.lines().collect();
    let mut line = 0usize;
    while line < expected_lines.len()
        && line < actual_lines.len()
        && expected_lines[line] == actual_lines[line]
    {
        line += 1;
    }
    let start = line.saturating_sub(2);
    let mut out = format!("first difference at line {} (1-based)\n", line + 1);
    out.push_str("--- expected ---\n");
    out.push_str(&expected_lines[start..expected_lines.len().min(start + 12)].join("\n"));
    out.push_str("\n--- actual ---\n");
    out.push_str(&actual_lines[start..actual_lines.len().min(start + 12)].join("\n"));
    if expected_lines.len() > start + 12 || actual_lines.len() > start + 12 {
        out.push_str("\n... (truncated)");
    }
    out
}

fn failure_detail(case: &Case, expected: &[u8], execution: &Execution, args: &[String]) -> String {
    let mut out = format!(
        "[{}] {} ({})\nargs: {:?}\n",
        case.id, case.name, case.suite, args
    );
    if let Some(error) = &execution.error {
        out.push_str(&format!("execution error: {}\n", error));
    }
    if !execution.stderr.trim().is_empty() {
        out.push_str(&format!(
            "stderr: {}\n",
            text_preview(execution.stderr.as_bytes(), 8)
        ));
    }
    out.push_str(&format!(
        "exit status: {:?}\n",
        execution.status
    ));
    out.push_str(&diff_preview(expected, &execution.stdout));
    out
}

fn replace_bytes(data: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}

fn rewrite_network_text(text: &str, base: &str, host: &str) -> String {
    let text = text
        .replace(
            "https://example.org/invalid",
            &format!("{}/invalid", base),
        )
        .replace("https://example.org", base)
        .replace("http://example.org", base)
        .replace("http://www.google.de", &format!("{}/google.de", base))
        .replace("https://videlibri.sourceforge.net", base)
        .replace("http://videlibri.sourceforge.net", base);
    text.replace("videlibri.sourceforge.net", host)
}

fn adapt_network_expected(expected: &[u8], server: &MockServer) -> Vec<u8> {
    let base = server.base_url();
    let host = server.host();
    let text = String::from_utf8_lossy(expected);
    rewrite_network_text(&text, &base, &host).into_bytes()
}

struct FileModuleContext {
    run_dir: PathBuf,
    temp_text: String,
    root_text: String,
    work_dir_text: String,
}

impl FileModuleContext {
    fn new(work_dir: &Path) -> FileModuleContext {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let target_tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let run_dir = target_tmp.join(format!(
            "upstream-compat-{}-{}-{}",
            std::process::id(),
            stamp,
            sequence
        ));
        let temp_dir = run_dir.join("tmp");
        fs::create_dir_all(&temp_dir).expect("create upstream file-module temp directory");
        let root = temp_dir.join("xidel").join("file").join("test");
        FileModuleContext {
            run_dir,
            temp_text: temp_dir.to_string_lossy().to_string(),
            root_text: root.to_string_lossy().replace('\\', "/"),
            work_dir_text: work_dir.to_string_lossy().to_string(),
        }
    }
}

impl Drop for FileModuleContext {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.run_dir);
    }
}

fn adapt_file_module_expected(
    case: &Case,
    expected: &[u8],
    context: &FileModuleContext,
) -> Vec<u8> {
    match case.name {
        "file/separators" => {
            let path_separator = if cfg!(windows) { ";" } else { ":" };
            format!("{}\n\n\n{}\n", std::path::MAIN_SEPARATOR, path_separator).into_bytes()
        }
        "file/temp-dir" => format!(
            "{}{}\n",
            context.temp_text,
            std::path::MAIN_SEPARATOR
        )
        .into_bytes(),
        "file/current-dir-tests" => {
            let cwd = &context.work_dir_text;
            let joined = Path::new(cwd)
                .join("abc")
                .join("xyz")
                .to_string_lossy()
                .to_string();
            format!("{}\n{}\n{}\n", cwd, cwd, joined).into_bytes()
        }
        "file/path-to-native" => {
            // The first output line is the input string unchanged; the next
            // three are platform-native paths from file:path-to-native().
            let separator = std::path::MAIN_SEPARATOR.to_string();
            let native_root = context.root_text.replace('/', &separator);
            format!(
                "{}\n{}{}\n{}{}latin1\n{}{}utf8\n",
                context.root_text,
                native_root,
                separator,
                native_root,
                separator,
                native_root,
                separator
            )
            .into_bytes()
        }
        _ => replace_bytes(
            expected,
            b"/tmp/xidel/file/test",
            context.root_text.as_bytes(),
        ),
    }
}

fn prepare_args(
    case: &Case,
    server: &MockServer,
    file_context: &FileModuleContext,
) -> Vec<String> {
    match case.class {
        CaseClass::Local => case.args.iter().map(|arg| arg.to_string()).collect(),
        CaseClass::Network => {
            let base = server.base_url();
            let host = server.host();
            case.args
                .iter()
                .map(|arg| rewrite_network_text(arg, &base, &host))
                .collect()
        }
        CaseClass::FileModule => case
            .args
            .iter()
            .map(|arg| arg.replace("/tmp/xidel/file/test", &file_context.root_text))
            .collect(),
    }
}

fn prepare_env(case: &Case, file_context: &FileModuleContext) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = case
        .env
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    match case.class {
        CaseClass::Local => {}
        CaseClass::Network => {
            env.push(("NO_PROXY".to_string(), "127.0.0.1,localhost".to_string()));
            env.push(("no_proxy".to_string(), "127.0.0.1,localhost".to_string()));
        }
        CaseClass::FileModule => {
            env.retain(|(name, _)| {
                !name.eq_ignore_ascii_case("TEMP")
                    && !name.eq_ignore_ascii_case("TMP")
                    && !name.eq_ignore_ascii_case("TMPDIR")
            });
            env.push(("TEMP".to_string(), file_context.temp_text.clone()));
            env.push(("TMP".to_string(), file_context.temp_text.clone()));
            env.push(("TMPDIR".to_string(), file_context.temp_text.clone()));
        }
    }
    env
}

fn adapt_expected(
    case: &Case,
    expected: &[u8],
    server: &MockServer,
    file_context: &FileModuleContext,
) -> Vec<u8> {
    match case.class {
        CaseClass::Local => expected.to_vec(),
        CaseClass::Network => adapt_network_expected(expected, server),
        CaseClass::FileModule => adapt_file_module_expected(case, expected, file_context),
    }
}

#[derive(Clone, Copy, Default)]
struct ClassSummary {
    total: usize,
    matched: usize,
    known_total: usize,
    known_matches: usize,
    active_total: usize,
    active_matches: usize,
}

impl ClassSummary {
    fn active_failures(&self) -> usize {
        self.active_total - self.active_matches
    }
}

const CLASS_LABELS: [&str; 3] = ["Local", "Network", "File module"];

fn class_index(class: CaseClass) -> usize {
    match class {
        CaseClass::Local => 0,
        CaseClass::Network => 1,
        CaseClass::FileModule => 2,
    }
}

fn class_label(class: CaseClass) -> &'static str {
    CLASS_LABELS[class_index(class)]
}

fn percent(matched: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        matched as f64 * 100.0 / total as f64
    }
}

#[test]
fn upstream_inventory_is_consistent() {
    let mut ids = HashSet::new();
    let mut local = 0usize;
    let mut local_known = 0usize;
    let mut network_known = 0usize;
    let mut file_module_known = 0usize;
    let mut network = 0usize;
    let mut file_module = 0usize;

    for case in CASES {
        assert!(ids.insert(case.id), "duplicate case id {}", case.id);
        assert!(
            fixture_path(case).is_file(),
            "missing fixture for {} ({}) at {}",
            case.id,
            case.name,
            fixture_path(case).display()
        );
        assert!(
            case.suite == "tests.sh" || case.suite == "tests-file-module.sh",
            "unexpected suite {} for {}",
            case.suite,
            case.id
        );
        match case.class {
            CaseClass::Local => {
                local += 1;
                if case.known_gap.is_some() {
                    local_known += 1;
                }
            }
            CaseClass::Network => {
                network += 1;
                if case.known_gap.is_some() {
                    network_known += 1;
                }
            }
            CaseClass::FileModule => {
                file_module += 1;
                if case.known_gap.is_some() {
                    file_module_known += 1;
                }
            }
        }
        if let Some(reason) = case.known_gap {
            assert!(
                !reason.trim().is_empty(),
                "empty known-gap reason for {}",
                case.id
            );
        }
    }

    assert!(!UPSTREAM_COMMIT.is_empty());
    // Baseline inventory converted from deep-soft/xidel @ 601e6b239a84.
    // Update these numbers when the upstream corpus or known-gap list changes.
    assert_eq!(CASES.len(), 534);
    assert_eq!(local, 462);
    assert_eq!(local_known, 0);
    assert_eq!(network, 37);
    assert_eq!(network_known, 0);
    assert_eq!(file_module, 35);
    assert_eq!(file_module_known, 0);
}

#[test]
fn upstream_compatibility() {
    let server = MockServer::start();
    let file_context = FileModuleContext::new(&corpus_root());

    let mut summaries = [ClassSummary::default(); 3];
    let mut known_rows: Vec<(&'static str, &'static str, &'static str, &'static str, bool)> =
        Vec::new();
    let mut fixed_known: Vec<String> = Vec::new();
    let mut active_failures: Vec<String> = Vec::new();
    let mut active_failure_names: Vec<String> = Vec::new();

    for case in CASES {
        let args = prepare_args(case, &server, &file_context);
        if case.class == CaseClass::Network {
            for arg in &args {
                assert!(
                    !arg.contains("example.org")
                        && !arg.contains("www.google.de")
                        && !arg.contains("videlibri.sourceforge.net"),
                    "network URL was not rewritten for {} ({}): {}",
                    case.id,
                    case.name,
                    arg
                );
            }
        }
        let env = prepare_env(case, &file_context);
        let summary = &mut summaries[class_index(case.class)];
        summary.total += 1;

        let fixture = fs::read(fixture_path(case));
        let (expected, execution) = match fixture {
            Ok(raw) => {
                let expected = adapt_expected(case, &raw, &server, &file_context);
                let execution = execute_case(case, &args, &env);
                (expected, execution)
            }
            Err(error) => (
                Vec::new(),
                Execution {
                    stdout: Vec::new(),
                    stderr: String::new(),
                    status: None,
                    error: Some(format!("cannot read fixture: {}", error)),
                },
            ),
        };
        let expected_norm = normalize_crlf(&expected);
        let matched =
            execution.error.is_none() && normalize_crlf(&execution.stdout) == expected_norm;

        if matched {
            summary.matched += 1;
        }
        if let Some(reason) = case.known_gap {
            summary.known_total += 1;
            known_rows.push((
                class_label(case.class),
                case.id,
                case.name,
                reason,
                matched,
            ));
            if matched {
                summary.known_matches += 1;
                fixed_known.push(format!("{} ({})", case.id, case.name));
            }
        } else {
            summary.active_total += 1;
            if matched {
                summary.active_matches += 1;
            } else {
                active_failure_names.push(format!("{} ({})", case.id, case.name));
                active_failures.push(failure_detail(case, &expected_norm, &execution, &args));
            }
        }
    }

    let total: usize = summaries.iter().map(|s| s.total).sum();
    let matched_total: usize = summaries.iter().map(|s| s.matched).sum();
    let known_total: usize = summaries.iter().map(|s| s.known_total).sum();
    let known_matches: usize = summaries.iter().map(|s| s.known_matches).sum();
    let active_failure_count: usize = summaries.iter().map(|s| s.active_failures()).sum();

    let mut report = String::new();
    report.push_str("# Upstream Xidel compatibility report\n\n");
    report.push_str(&format!("Upstream commit: `{}`\n\n", UPSTREAM_COMMIT));
    report.push_str("Generated by `cargo test --test upstream_compat`.\n");
    report.push_str("Network cases use a loopback HTTP mock; file-module cases use a temporary workspace with portable path substitutions.\n\n");
    report.push_str("## Summary\n\n");
    report.push_str(&format!("- Converted cases: **{}**\n", CASES.len()));
    report.push_str(&format!(
        "- Overall compatibility: **{} / {} ({:.2}%)** exact fixture matches\n",
        matched_total,
        total,
        percent(matched_total, total)
    ));
    report.push_str(&format!(
        "- Known gaps: **{}** ({} still failing, {} now passing)\n",
        known_total,
        known_total - known_matches,
        known_matches
    ));
    report.push_str(&format!(
        "- Unexpected active failures: **{}**\n",
        active_failure_count
    ));
    report.push_str("\n## Per-class summary\n\n");
    report.push_str("| Class | Cases | Matches | Compatibility | Known gaps | Active failures |\n");
    report.push_str("| --- | ---: | ---: | ---: | ---: | ---: |\n");
    for (index, summary) in summaries.iter().enumerate() {
        report.push_str(&format!(
            "| {} | {} | {} | {:.2}% | {} | {} |\n",
            CLASS_LABELS[index],
            summary.total,
            summary.matched,
            percent(summary.matched, summary.total),
            summary.known_total,
            summary.active_failures()
        ));
    }

    report.push_str("\n## Known gaps\n\n");
    report.push_str("These fixtures are expected to differ from upstream.  They are still executed so the percentages above reflect the real compatibility rate.\n\n");
    report.push_str("| Class | Case | Fixture | Status | Reason |\n");
    report.push_str("| --- | --- | --- | --- | --- |\n");
    for (class, id, name, reason, matched) in &known_rows {
        report.push_str(&format!(
            "| {} | {} | `{}` | {} | {} |\n",
            class,
            id,
            name,
            if *matched { "now passes" } else { "known failure" },
            reason
        ));
    }
    report.push_str("\n## Unexpected active failures\n\n");
    if active_failures.is_empty() {
        report.push_str("None.\n");
    } else {
        report.push_str(&format!(
            "{} active case(s) failed: {}\n\n",
            active_failures.len(),
            active_failure_names.join(", ")
        ));
        for detail in &active_failures {
            report.push_str("```text\n");
            report.push_str(detail);
            report.push_str("\n```\n\n");
        }
    }

    let path = report_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(error) = fs::write(&path, &report) {
        eprintln!("warning: could not write {}: {}", path.display(), error);
    }

    println!(
        "upstream compatibility: overall {}/{} ({:.2}%), local {}/{} ({:.2}%), network {}/{} ({:.2}%), file-module {}/{} ({:.2}%), {} known gaps, {} active failures, {} fixed known gaps; report: {}",
        matched_total,
        total,
        percent(matched_total, total),
        summaries[0].matched,
        summaries[0].total,
        percent(summaries[0].matched, summaries[0].total),
        summaries[1].matched,
        summaries[1].total,
        percent(summaries[1].matched, summaries[1].total),
        summaries[2].matched,
        summaries[2].total,
        percent(summaries[2].matched, summaries[2].total),
        known_total,
        active_failure_count,
        fixed_known.len(),
        path.display()
    );

    if !fixed_known.is_empty() {
        panic!(
            "known gap(s) now pass; remove them from the known-gap files and regenerate: {}",
            fixed_known.join(", ")
        );
    }
    assert!(
        active_failures.is_empty(),
        "{} active compatibility case(s) failed: {}\n\n{}\nFull report: {}",
        active_failures.len(),
        active_failure_names.join(", "),
        active_failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n\n"),
        path.display()
    );
}
