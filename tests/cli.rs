use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rxidel")
}

fn run_with_stdin(args: &[&str], stdin_data: Option<&str>) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args(args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().expect("spawn rxidel");
    if let Some(data) = stdin_data {
        child
            .stdin
            .take()
            .expect("stdin pipe")
            .write_all(data.as_bytes())
            .expect("write stdin");
    }
    child.wait_with_output().expect("wait for rxidel")
}

fn run(args: &[&str]) -> Output {
    run_with_stdin(args, None)
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

fn tmp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "rxidel-test-{}-{}-{}",
        tag, nanos, n
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn path_arg(p: &std::path::Path) -> String {
    p.to_string_lossy().to_string()
}

#[test]
fn version_and_help() {
    let out = run(&["--version"]);
    assert!(out.status.success());
    assert!(stdout(&out).contains("rxidel"));
    let out = run(&["--help"]);
    assert!(out.status.success());
    let text = stdout(&out);
    assert!(text.contains("--extract"));
    assert!(text.contains("--follow"));
}

#[test]
fn xpath_title_and_css_selector() {
    let out = run(&["<html><head><title>Hello</title></head><body><a class=\"x\">link</a></body></html>", "-e", "//title"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "Hello\n");

    let out = run(&["<a>hallo<b>cc</b></a>", "--css", "b"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "cc\n");
}

#[test]
fn css_function_and_follow_css() {
    let out = run(&[
        "<html><body><a class=\"item\" href=\"/a\">A</a><a class=\"item\" href=\"/b\">B</a></body></html>",
        "-e",
        "css('a')/@href",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "/a\n/b\n");

    let dir = tmp_dir("css-follow");
    let a = dir.join("a.html");
    let b = dir.join("b.html");
    fs::write(&a, "<html><title>AAA</title><a class=\"next\" href=\"b.html\">b</a></html>").unwrap();
    fs::write(&b, "<html><title>BBB</title></html>").unwrap();
    let out = run(&[&path_arg(&a), "-f", "css('a.next')", "-e", "//title"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "BBB\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pattern_template_and_named_variables() {
    let out = run(&["<a>foobar</a>", "-e", "<a>{.}</a>"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "foobar\n");

    let out = run(&[
        "<x><title>T</title><a href=\"1\">one</a><a href=\"2\">two</a></x>",
        "-e",
        "<title>{title:=.}</title><a>{.}</a>*",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "title := T\nresult := one\nresult := two\n");
}

#[test]
fn json_input_and_jsoniq_access() {
    let json = r#"{"root": [{"property": 10}, {"property": 20}], "b": 17, "c": [1,2,3,4], "d": "hausmaus", "e": 999, "f": "+-+", "g": false, "h": null}"#;
    let expr = "(($json).b, (.).c, .(\"d\"), . ! e, . / f, . // property, $json.h)";
    let out = run(&[json, "-e", expr]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "17\n[1, 2, 3, 4]\nhausmaus\n999\n+-+\n10\n20\n");
}

#[test]
fn flwor_and_builtin_functions() {
    let out = run(&["-e", "for $x in (3,1,2) order by $x return $x*2"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "2\n4\n6\n");

    let out = run(&["-e", "string-join((1,2,3), \"-\"), upper-case(\"abc\"), substring(\"12345\",2,3), matches(\"abc123\", \"[0-9]+\")"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "1-2-3\nABC\n234\ntrue\n");
}

#[test]
fn xquery_constructors_and_prolog() {
    let out = run(&["--xquery", "declare variable $n := 3; <a id=\"x\">{1 to $n}</a>", "--output-format", "xml"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("<a id=\"x\">1 2 3</a>"), "{}", text);
}

#[test]
fn xquery_entities_vs_xpath() {
    let out = run(&["-e", "'&gt;'"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), ">\n");

    let out = run(&["--xpath", "'&gt;'"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "&gt;\n");
}

#[test]
fn structured_output_formats() {
    let out = run(&[
        "<x><a>1</a><a>2</a><a>3</a></x>",
        "-e",
        "<a>{.}</a>*",
        "--output-format",
        "json-wrapped",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "[\n{\n\"result\": [\"1\", \"2\", \"3\"]\n}\n]\n");

    let out = run(&[
        "<x><a>1</a><a>2</a></x>",
        "-e",
        "<a>{.}</a>*",
        "--output-format",
        "xml-wrapped",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("<seq>"));
    assert!(text.contains("<result>1</result>"));
    assert!(text.contains("<result>2</result>"));

    let out = run(&["<x>123</x>", "-e", "/x", "--output-format", "xml"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stdout(&out),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<x>123</x>\n"
    );
}

#[test]
fn follow_links_from_local_files() {
    let dir = tmp_dir("follow");
    let a = dir.join("a.xml");
    let b = dir.join("b.xml");
    fs::write(&a, "<html><title>AAA</title><a href=\"b.xml\">b</a></html>").unwrap();
    fs::write(&b, "<html><title>BBB</title></html>").unwrap();
    let out = run(&[&path_arg(&a), "-f", "//a", "-e", "//title"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "BBB\n");
    let out = run(&[&path_arg(&a), "-e", "//title", "-f", "//a"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "AAA\nBBB\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn piped_stdin_is_implicit_input() {
    let data = r#"[null, {"a": null, "b": 1}]"#;
    let out = run_with_stdin(
        &["--json-mode", "unified", "-e", "count($json(1)), jn:is-null($json(1)), count($json(2)?b)"],
        Some(data),
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "0\nfalse\n1\n");
}

#[test]
fn expression_can_be_read_from_stdin() {
    let out = run_with_stdin(
        &["<test>123<x/>foo<abc2>bar2!</abc2>def<x/></test>", "-e", "-"],
        Some("//abc2"),
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "bar2!\n");
}

#[test]
fn modules_and_relative_imports() {
    let dir = tmp_dir("modules");
    let mod_a = dir.join("module.xq");
    let mod_b = dir.join("module2.xqm");
    fs::write(
        &mod_a,
        "module namespace demo = \"urn:demo\";\ndeclare variable $demo:base := 21;\ndeclare function demo:twice($x) { $x * 2 };\n",
    )
    .unwrap();
    fs::write(
        &mod_b,
        "module namespace demo2 = \"urn:demo2\";\nimport module namespace demo = \"urn:demo\" at \"module.xq\";\ndeclare variable $demo2:answer := $demo:base * 2;\n",
    )
    .unwrap();
    let out = run(&[
        "--module",
        &path_arg(&mod_b),
        "-e",
        "$demo2:answer, demo:twice(4)",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "42\n8\n");

    let out = run(&[
        "-e",
        "import module namespace d = \"urn:demo2\" at \"module2.xqm\"; $d:answer",
    ]);
    // Without a module path, the relative location is resolved from the cwd,
    // so this must fail cleanly rather than panic.
    assert!(!out.status.success());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn multipage_template() {
    let dir = tmp_dir("multipage");
    let a = dir.join("a.xml");
    let b = dir.join("b.xml");
    fs::write(&a, "<html><title>AAA</title></html>").unwrap();
    fs::write(&b, "<html><title>BBB</title></html>").unwrap();
    let pa = path_arg(&a).replace('\\', "/");
    let pb = path_arg(&b).replace('\\', "/");
    let action = format!(
        "<action><loop var=\"page\" list='(\"{}\", \"{}\")'><page url=\"{{$page}}\"/><pattern><title>{{.}}</title></pattern></loop></action>",
        pa, pb
    );
    let out = run(&["--extract-kind=multipage", "--extract", &action]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "_result := AAA\n_result := BBB\n");

    let out = run(&[
        "--extract-kind=multipage",
        "--extract",
        "<action><variable name=\"test\">1+2+3</variable></action>",
        "--xpath",
        "$test",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "6\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn output_indentation_and_json_null_modes() {
    let out = run(&[
        "-e",
        "element nodes {(1 to 2) ! element node {attribute id {.}, \"value\" || .}}",
        "--output-node-format=xml",
        "--output-node-indent",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stdout(&out),
        "<nodes>\n  <node id=\"1\">value1</node>\n  <node id=\"2\">value2</node>\n</nodes>\n"
    );

    let out = run_with_stdin(
        &["--json-mode", "jsoniq", "-e", "count($json(1)), jn:is-null($json(1))"],
        Some("[null, 1]"),
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "1\ntrue\n");
}

#[test]
fn help_and_bad_input_exit_codes() {
    let out = run(&["--definitely-not-an-option"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("unknown option"));

    let out = run(&["C:/definitely/not/a/real/file.xml", "-e", "//title"]);
    assert!(!out.status.success());
}

#[test]
fn file_module_roundtrip() {
    let dir = tmp_dir("file");
    let file = dir.join("data.txt");
    let dir_s = path_arg(&dir).replace('\\', "/");
    let expr = format!(
        "file:create-dir('{dir}'), file:write-text('{dir}/data.txt', 'hello'), file:read-text('{dir}/data.txt'), file:exists('{file}')",
        dir = dir_s,
        file = file.to_string_lossy().replace('\\', "/")
    );
    let out = run(&["--xquery", &expr]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "hello\ntrue\n");
    let _ = fs::remove_dir_all(&dir);
}
