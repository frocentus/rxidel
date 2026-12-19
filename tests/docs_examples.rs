//! Behavioral tests derived from the user and project documentation.
//!
//! These tests complement `tests/cli.rs` and the converted upstream corpus by
//! exercising examples and contracts that are described in `docs/` but are not
//! covered well by the word-for-word upstream tests: input formats,
//! documentation examples for XPath/XQuery/JSON/CSS/patterns, multipage
//! controls, grouping/follow behavior, output formats, file functions and
//! compound commands.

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

fn run_cli_env(args: &[&str], stdin_data: Option<&str>, envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args(args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.env_remove("XIDEL_OPTIONS");
    for (name, value) in envs {
        cmd.env(name, value);
    }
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

fn run_cli(args: &[&str]) -> Output {
    run_cli_env(args, None, &[])
}

fn run_cli_with_stdin(args: &[&str], stdin_data: &str) -> Output {
    run_cli_env(args, Some(stdin_data), &[])
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

fn assert_stdout(out: &Output, expected: &str) {
    assert!(out.status.success(), "stderr: {}", stderr(out));
    assert_eq!(stdout(out), expected, "stderr: {}", stderr(out));
}

fn assert_failure(out: &Output) {
    assert!(
        !out.status.success(),
        "command unexpectedly succeeded; stdout: {} stderr: {}",
        stdout(out),
        stderr(out)
    );
}

fn tmp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("rxidel-doc-test-{}-{}-{}", tag, nanos, n));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn path_arg(p: &std::path::Path) -> String {
    p.to_string_lossy().to_string()
}

#[test]
fn documented_cli_inputs_formats_and_stdin() {
    assert_stdout(
        &run_cli(&["--input", "<x><title>T</title></x>", "-e", "//title"]),
        "T\n",
    );
    assert_stdout(
        &run_cli(&["--input-format", "text", "hello", "-e", "."]),
        "hello\n",
    );
    assert_stdout(
        &run_cli(&[
            "--input-format",
            "json",
            "{\"a\":1,}",
            "-e",
            "$json(\"a\")",
        ]),
        "1\n",
    );
    assert_failure(&run_cli(&[
        "--input-format",
        "json-strict",
        "{\"a\":1,}",
        "-e",
        "//x",
    ]));
    assert_stdout(
        &run_cli(&["--input-format", "xml", "<a><b>x</a>", "-e", "//b"]),
        "x\n",
    );
    assert_failure(&run_cli(&[
        "--input-format",
        "xml-strict",
        "<a><b></a>",
        "-e",
        "//b",
    ]));
    assert_stdout(
        &run_cli(&[
            "--input-format",
            "xml-strict",
            "<!DOCTYPE x [<!ENTITY e \"value\">]><x>&e;</x>",
            "-e",
            "//x",
        ]),
        "value\n",
    );
    assert_stdout(
        &run_cli_with_stdin(&["<x><title>T</title></x>", "--extract-file", "-"], "//title"),
        "T\n",
    );
    assert_stdout(
        &run_cli(&[
            "<table><tr><td>a</td></tr></table>",
            "-e",
            "count(//table/tr), count(//table/tbody/tr), count(//table//tr)",
        ]),
        "0\n1\n1\n",
    );
}

#[test]
fn documented_cli_environment_query_files_and_follow_files() {
    let dir = tmp_dir("cli");
    fs::write(
        dir.join("module.xqm"),
        "module namespace m = \"urn:docs\";\ndeclare function m:answer() { 42 };\n",
    )
    .unwrap();
    fs::write(
        dir.join("main.xq"),
        "import module namespace m = \"urn:docs\" at \"module.xqm\";\nm:answer()\n",
    )
    .unwrap();
    fs::write(
        dir.join("a.html"),
        "<html><title>A</title><a href=\"b.html\">b</a></html>",
    )
    .unwrap();
    fs::write(dir.join("b.html"), "<html><title>B</title></html>").unwrap();

    let main_s = path_arg(&dir.join("main.xq"));
    assert_stdout(&run_cli(&[&main_s]), "42\n");

    assert_stdout(
        &run_cli_env(
            &["<x><title>Env</title></x>"],
            None,
            &[("XIDEL_OPTIONS", "-e //title")],
        ),
        "Env\n",
    );
    assert_stdout(
        &run_cli_env(
            &["--variable", "DOC_VAR", "--xquery", "$DOC_VAR"],
            None,
            &[("DOC_VAR", "abc")],
        ),
        "abc\n",
    );

    let dir_s = path_arg(&dir).replace('\\', "/");
    let query = "import module namespace m = \"urn:docs\" at \"module.xqm\"; m:answer()";
    assert_stdout(
        &run_cli(&["--module-path", &dir_s, "-e", query]),
        "42\n",
    );

    let a_s = path_arg(&dir.join("a.html"));
    assert_stdout(
        &run_cli_with_stdin(&[&a_s, "--follow-file", "-", "-e", "//title"], "//a"),
        "B\n",
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn documented_xpath_paths_axes_and_operators() {
    let xml = "<root><a id=\"1\">A</a><b id=\"2\">B</b><c id=\"3\">C</c></root>";
    assert_stdout(
        &run_cli(&[
            xml,
            "-e",
            "//b/preceding-sibling::a/@id, //b/following-sibling::c/@id, (//a | //c)/@id, //b/ancestor::root/name(), count(//* except //b), count(//* intersect //b), //*[self::a or self::c]/@id",
        ]),
        "1\n3\n1\n3\nroot\n3\n1\n1\n3\n",
    );

    // The documented caveat: `/` has node-set ordering/deduplication behavior,
    // while `!` preserves duplicates and evaluation order.
    let docs = "<root><a id=\"1\"/><a id=\"2\"/></root>";
    assert_stdout(
        &run_cli(&[docs, "-e", "(//a, //a) ! @id"]),
        "1\n2\n1\n2\n",
    );
    assert_stdout(&run_cli(&[docs, "-e", "(//a, //a)/@id"]), "1\n2\n");
}

#[test]
fn documented_xquery_constructs_maps_and_arrays() {
    assert_stdout(
        &run_cli(&[
            "--xquery",
            "switch (2) case 1 return \"one\" case 2 return \"two\" default return \"other\"",
        ]),
        "two\n",
    );
    assert_stdout(&run_cli(&["--xquery", "\"abc\" => upper-case()"]), "ABC\n");
    assert_stdout(&run_cli(&["-e", "x\"sum={1+2}\""]), "sum=3\n");
    assert_stdout(
        &run_cli(&[
            "--xquery",
            "some $x in (1,2,3) satisfies $x > 2",
        ]),
        "true\n",
    );
    assert_stdout(
        &run_cli(&[
            "--xquery",
            "let $double := function($x) { $x * 2 } return $double(21)",
        ]),
        "42\n",
    );
    assert_stdout(
        &run_cli(&["--xquery", "\"abc\" instance of xs:string"]),
        "true\n",
    );
    assert_stdout(
        &run_cli(&["--xquery", "let $f := count#1 return $f((1,2,3))"]),
        "3\n",
    );
    assert_stdout(
        &run_cli(&[
            "--xquery",
            "let $m := map { \"a\": 1, \"b\": 2 }, $a := [\"x\", {\"y\": 2}] return ($m?a, map:size($m), $a?1, $a?2?y, array:size($a))",
        ]),
        "1\n2\nx\n2\n2\n",
    );
    assert_stdout(
        &run_cli(&[
            "-e",
            "element x { attribute id {\"a\"}, text {\"body\"} }",
            "--output-node-format",
            "xml",
        ]),
        "<x id=\"a\">body</x>\n",
    );
}

#[test]
fn documented_json_access_modes_and_literals() {
    let items = "{\"items\":[{\"name\":\"one\"},{\"name\":\"two\"}]}";
    assert_stdout(
        &run_cli(&[items, "-e", "$json(\"items\")()(\"name\")"]),
        "one\ntwo\n",
    );
    assert_stdout(
        &run_cli(&[
            items,
            "-e",
            "for $x in ($json).items?* return ($x).name",
        ]),
        "one\ntwo\n",
    );

    let nulls = "[null, {\"a\": null, \"b\": 1}]";
    assert_stdout(
        &run_cli(&[
            "--json-mode",
            "unified",
            nulls,
            "-e",
            "count($json(1)), jn:is-null($json(1)), count($json(2)?a), jn:is-null($json?2?a), count($json(2)?b), jn:is-null($json?2?b)",
        ]),
        "0\nfalse\n0\nfalse\n1\nfalse\n",
    );
    assert_stdout(
        &run_cli(&[
            "--json-mode",
            "jsoniq",
            nulls,
            "-e",
            "count($json(1)), jn:is-null($json(1)), count($json(2)?a), jn:is-null($json?2?a), count($json(2)?b), jn:is-null($json?2?b)",
        ]),
        "1\ntrue\n1\ntrue\n1\nfalse\n",
    );

    assert_stdout(
        &run_cli(&[
            "--json-mode",
            "jsoniq",
            "--xquery",
            "let $a := [(), 1 to 3], $o := {\"a\": (), \"c\": (1,2)} return (array:size($a), count($o?a), count($o?c))",
        ]),
        "3\n1\n1\n",
    );
    assert_stdout(
        &run_cli(&[
            "--json-mode",
            "unified",
            "--xquery",
            "let $a := [(), 1 to 3], $o := {\"a\": (), \"c\": (1,2)} return (array:size($a), count($o?a), count($o?c))",
        ]),
        "2\n0\n2\n",
    );
    assert_stdout(
        &run_cli(&[
            "--xquery",
            "let $u := parse-json(\"[null]\"), $j := jn:parse-json(\"[null]\") return (count(array:get($u,1)), jn:is-null(array:get($u,1)), count(array:get($j,1)), jn:is-null(array:get($j,1)))",
        ]),
        "0\nfalse\n1\ntrue\n",
    );

    assert_failure(&run_cli(&["--json-mode", "standard", "-e", "true, false, null"]));
    assert_stdout(
        &run_cli(&[
            "--no-json-literals=false",
            "--json-mode",
            "standard",
            "-e",
            "true, false, null",
        ]),
        "true\nfalse\nnull\n",
    );
    assert_failure(&run_cli(&[
        "--no-json-literals",
        "--json-mode",
        "unified",
        "-e",
        "true",
    ]));
    assert_stdout(
        &run_cli(&["--json-mode", "jsoniq", "-e", "true, false, null"]),
        "true\nfalse\nnull\n",
    );
    assert_failure(&run_cli(&["--json-mode", "standard", "-e", "{\"a\":1}.a"]));
    assert_stdout(&run_cli(&["-e", "{\"a\":1}.a"]), "1\n");
}

#[test]
fn documented_css_selectors() {
    let page = "<ul><li class=\"item\">a</li><li class=\"item skip\">b</li><li class=\"item\" data-x=\"foo1\"><span>c</span></li></ul>";
    assert_stdout(
        &run_cli(&[
            page,
            "--css",
            "li.item:not(.skip)[data-x^=\"foo\"]:has(span)",
        ]),
        "c\n",
    );
    assert_stdout(
        &run_cli(&[page, "--css", "ul > li:nth-child(2)"]),
        "b\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x><div><b>B</b></div></x>",
            "-e",
            "css('b', //div)",
        ]),
        "B\n",
    );
}

#[test]
fn documented_pattern_controls_and_labels() {
    assert_stdout(
        &run_cli(&[
            "<x><a class=\"item\" href=\"/one\">First</a></x>",
            "-e",
            "<a class=\"item\" href=\"{link:=@href}\">{title:=.}</a>+",
        ]),
        "link := /one\ntitle := First\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x><a>H</a><b>B</b></x>",
            "-e",
            "<x><a>{heading:=.}</a><b>{.}</b></x>",
        ]),
        "heading := H\nresult := B\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x><a>H</a><b>B</b></x>",
            "-e",
            "<x><a>{heading:=.}</a><b>{.}</b></x>",
            "--default-variable-name",
            "item",
        ]),
        "heading := H\nitem := B\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x><a>H</a><b>B</b></x>",
            "-e",
            "<x><a>{heading:=.}</a><b>{.}</b></x>",
            "--hide-variable-names",
        ]),
        "H\nB\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x><a>A</a></x>",
            "-e",
            "<x><a>{.}</a><b t:optional=\"true\">{.}</b></x>",
        ]),
        "A\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x><a>A</a><b>B</b></x>",
            "-e",
            "<x><a>{.}</a><t:if test=\"true()\"><b>{.}</b></t:if></x>",
        ]),
        "A\nB\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x><a>A</a></x>",
            "-e",
            "<x><a t:condition=\"contains(., 'A')\">{.}</a></x>",
        ]),
        "A\n",
    );
    assert_stdout(
        &run_cli(&["<x><a>V</a></x>", "-e", "<x><a>{$name}</a></x>"]),
        "name := V\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x><a>1</a><a>2</a></x>",
            "-e",
            "<t:loop><a>{.}</a></t:loop>",
        ]),
        "1\n2\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x><a>1</a><a>2</a><a>3</a></x>",
            "-e",
            "<a>{.}</a>{2}",
        ]),
        "1\n2\n",
    );
    let mismatch = run_cli(&["<x><a>1</a></x>", "-e", "<x><b>{.}</b></x>"]);
    assert!(!mismatch.status.success(), "stdout: {}", stdout(&mismatch));
    assert!(
        stderr(&mismatch).contains("pattern matching failed"),
        "stderr: {}",
        stderr(&mismatch)
    );
    assert_eq!(stdout(&mismatch), "");
}

#[test]
fn documented_multipage_actions_and_controls() {
    let dir = tmp_dir("multipage");
    let template = r#"<actions>
  <action id="one"><variable name="a">10</variable></action>
  <action id="two"><variable name="b">20</variable></action>
  <action id="helper"><variable name="h">5</variable></action>
  <action id="main">
    <call action="helper"/>
    <variable name="n">2</variable>
    <if test="$n = 2"><s>flag := "yes"</s></if>
    <choose>
      <when test="$n > 5"><s>choice := "high"</s></when>
      <otherwise><s>choice := "low"</s></otherwise>
    </choose>
    <variable name="total">()</variable>
    <loop var="i" list="1 to 3"><s>total := ($total, $i * 10)</s></loop>
    <try><page url="missing-file"/><catch errors="*"><s>caught := true()</s></catch></try>
  </action>
</actions>"#;
    let template_path = dir.join("actions.xml");
    fs::write(&template_path, template).unwrap();
    let template_s = path_arg(&template_path);

    assert_stdout(
        &run_cli(&[
            "--template-action",
            "one,two,missing?",
            "--template-file",
            &template_s,
            "--xquery",
            "$a + $b",
        ]),
        "30\n",
    );
    assert_stdout(
        &run_cli(&[
            "--template-action",
            "main",
            "--template-file",
            &template_s,
            "--xquery",
            "($h, $flag, $choice, $total, $caught)",
        ]),
        "5\nyes\nlow\n10\n20\n30\ntrue\n",
    );
    assert_stdout(
        &run_cli(&[
            "--template-file",
            &template_s,
            "-e",
            "x:has-action(\"helper\"), x:has-action(\"nope\"), x:call-action(\"nope?\"), \"ok\"",
        ]),
        "true\nfalse\nok\n",
    );
    assert_stdout(
        &run_cli_with_stdin(
            &["--template-file", "-", "--xquery", "$z"],
            "<actions><action id=\"main\"><variable name=\"z\">7</variable></action></actions>",
        ),
        "7\n",
    );
    assert_stdout(
        &run_cli(&[
            "--extract-kind",
            "multipage",
            "--extract",
            "<action><variable name=\"z\">7</variable></action>",
            "--xquery",
            "$z",
        ]),
        "7\n",
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn documented_following_grouping_dedupe_depth_crawl_and_download() {
    let dir = tmp_dir("follow");
    let start = dir.join("start.html");
    let b = dir.join("b.html");
    let c = dir.join("c.html");
    fs::write(
        &start,
        "<html><title>Start</title><a href=\"b.html\">b1</a><a href=\"b.html\">b2</a></html>",
    )
    .unwrap();
    fs::write(
        &b,
        "<html><title>B</title><a href=\"c.html\">c</a></html>",
    )
    .unwrap();
    fs::write(&c, "<html><title>C</title></html>").unwrap();
    let start_s = path_arg(&start);

    assert_stdout(
        &run_cli(&[
            &start_s,
            "[",
            "-f",
            "//a",
            "-e",
            "//title",
            "]",
            "-e",
            "//title",
        ]),
        "B\nStart\n",
    );
    assert_stdout(
        &run_cli(&[&start_s, "-e", "//title", "-f", "//a"]),
        "Start\nB\nC\n",
    );
    assert_stdout(
        &run_cli(&[
            &start_s,
            "-e",
            "//title",
            "--follow-level",
            "1",
            "-f",
            "//a",
        ]),
        "Start\nB\n",
    );
    assert_stdout(
        &run_cli(&[&start_s, "-f", "//a", "-e", "//title"]),
        "B\n",
    );
    assert_stdout(
        &run_cli(&[
            &start_s,
            "-f",
            "//a",
            "-e",
            "//title",
            "--allow-repetitions",
        ]),
        "B\nB\n",
    );

    let download = dir.join("downloaded.html");
    let out = run_cli(&[
        &start_s,
        "-f",
        "//a",
        "--download",
        &path_arg(&download),
    ]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let saved = fs::read_to_string(&download).unwrap_or_default();
    assert!(saved.contains("<title>B</title>"), "saved: {}", saved);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn documented_following_request_objects_forms_and_follow_variable() {
    assert_stdout(
        &run_cli(&[
            "<x/>",
            "-f",
            "{\"data\":\"<root><title>Gen</title></root>\",\"input-format\":\"xml\"}",
            "-e",
            "//title",
        ]),
        "Gen\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x/>",
            "-e",
            "_follow := {\"data\":\"<root><title>Gen2</title></root>\",\"input-format\":\"xml\"}",
            "-f",
            ".",
            "-e",
            "//title",
        ]),
        "Gen2\n",
    );
    assert_stdout(
        &run_cli(&[
            "<form action=\"https://example.com/search\" method=\"post\"><input name=\"q\" value=\"rust\"/><input type=\"hidden\" name=\"lang\" value=\"en\"/></form>",
            "-e",
            "form(//form)(\"url\"), form(//form)(\"method\"), form(//form)(\"post\")",
        ]),
        "https://example.com/search\nPOST\nq=rust&lang=en\n",
    );
}

#[test]
fn documented_output_formats() {
    let expected_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xml>\n<a>1</a>\n<b>2</b>\n</xml>\n";
    assert_stdout(
        &run_cli(&[
            "<x>123</x>",
            "-e",
            "a:=1,b:=2",
            "--output-format",
            "xml",
        ]),
        expected_xml,
    );
    assert_stdout(
        &run_cli(&[
            "<x>123</x>",
            "-e",
            "a:=1,b:=2",
            "--output-format",
            "html",
        ]),
        "<!DOCTYPE html>\n<html><body>\n<span class=\"a\">1</span>\n<span class=\"b\">2</span>\n</body></html>\n",
    );

    let json_wrapped = run_cli(&[
        "-e",
        "(a:=1,b:=2,a:=3,c:=4)",
        "--output-format",
        "json-wrapped",
    ]);
    assert!(json_wrapped.status.success(), "stderr: {}", stderr(&json_wrapped));
    let json_text = stdout(&json_wrapped);
    assert!(json_text.contains("\"a\": [1, 3]"), "{}", json_text);
    assert!(json_text.contains("\"b\": 2"), "{}", json_text);
    assert!(json_text.contains("\"c\": 4"), "{}", json_text);

    let xml_wrapped = run_cli(&[
        "-e",
        "(a:=1,b:=2,a:=3,c:=4)",
        "--output-format",
        "xml-wrapped",
    ]);
    assert!(xml_wrapped.status.success(), "stderr: {}", stderr(&xml_wrapped));
    let xml_text = stdout(&xml_wrapped);
    assert!(xml_text.contains("<a>1</a>"), "{}", xml_text);
    assert!(xml_text.contains("<a>3</a>"), "{}", xml_text);
    assert!(xml_text.contains("<b>2</b>"), "{}", xml_text);

    let shell_page = "<html><title>T</title><a href=\"1\"/><a href=\"2\"/></html>";
    assert_stdout(
        &run_cli(&[
            shell_page,
            "-e",
            "title:=//title",
            "-e",
            "links:=//a/@href",
            "--output-format",
            "bash",
        ]),
        "title='T'\nlinks='1'\nlinks[0]=\"$links\"\nlinks[1]='2'\n",
    );
    assert_stdout(
        &run_cli(&[
            shell_page,
            "-e",
            "title:=//title",
            "-e",
            "links:=//a/@href",
            "--output-format",
            "cmd",
        ]),
        "SET title=T\nSET links=1\nSET links[0]=1\nSET links[1]=2\nSET #links=2\n",
    );
}

#[test]
fn documented_output_options() {
    assert_stdout(
        &run_cli(&[
            "<x><a>1</a></x>",
            "-e",
            "//a",
            "--output-format",
            "xml",
            "--output-header",
            "<items>",
            "--output-footer",
            "</items>",
        ]),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<items><a>1</a></items>",
    );
    assert_stdout(
        &run_cli(&["-e", "(1,2,3)", "--output-separator", ";"]),
        "1;2;3\n",
    );
    assert_stdout(
        &run_cli(&[
            "--extract-exclude",
            "a",
            "<x/>",
            "-e",
            "a:=1",
            "-e",
            "b:=2",
        ]),
        "b := 2\n",
    );
    assert_stdout(
        &run_cli(&[
            "--extract-include",
            "b",
            "<x/>",
            "-e",
            "a:=1",
            "-e",
            "b:=2",
        ]),
        "b := 2\n",
    );
    assert_stdout(
        &run_cli(&["-e", "\"a\"", "--print-type-annotations"]),
        "\"a\"\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x>123</x>",
            "-e",
            "a:=1,b:=2",
            "--output-format",
            "xml",
            "--output-declaration",
            "<?xml?>",
        ]),
        "<?xml?>\n<xml>\n<a>1</a>\n<b>2</b>\n</xml>\n",
    );
}

#[test]
fn documented_extension_functions() {
    assert_stdout(
        &run_cli(&[
            "<x><a href=\"1\">A</a></x>",
            "-e",
            "extract(\"abc123def456\", \"[0-9]+\"), join((1,2,3), \"-\"), x:integer(\"0x20\"), x:integer-to-base(255, 16), outer-xml(//a), inner-html(//x)",
        ]),
        "123\n456\n1-2-3\n32\nff\n<a href=\"1\">A</a>\n<a href=\"1\">A</a>\n",
    );
    assert_stdout(
        &run_cli(&[
            "<x><a>FOO</a><a>BAR</a></x>",
            "-e",
            "match(\"<a>{.}</a>+\", /x)",
        ]),
        "FOO\nBAR\n",
    );

    let dir = tmp_dir("xrequest");
    let path = dir.join("data.json");
    fs::write(&path, "{\"a\":1}").unwrap();
    let path_s = path_arg(&path).replace('\\', "/");
    let query = format!(
        "let $r := x:request('{}') return ($r(\"status\"), $r(\"json\")(\"a\"), contains($r(\"raw\"), '\"a\"'))",
        path_s
    );
    assert_stdout(&run_cli(&["--xquery", &query]), "200\n1\ntrue\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn documented_file_module() {
    let dir = tmp_dir("file");
    let root = path_arg(&dir).replace('\\', "/");
    let text_dir = format!("{}/text", root);
    let lines_dir = format!("{}/lines", root);
    let bin_dir = format!("{}/bin", root);
    let tree_dir = format!("{}/tree", root);

    let text_query = format!(
        "file:create-dir('{d}'), file:write-text('{d}/a.txt','hello'), file:append-text('{d}/a.txt',' world'), file:read-text('{d}/a.txt')",
        d = text_dir
    );
    assert_stdout(&run_cli(&["--xquery", &text_query]), "hello world\n");

    let lines_query = format!(
        "file:create-dir('{d}'), file:write-text-lines('{d}/b.txt',('one','two')), string-join(file:read-text-lines('{d}/b.txt'), ','), string-join(file:list('{d}'), ',')",
        d = lines_dir
    );
    assert_stdout(
        &run_cli(&["--xquery", &lines_query]),
        "one,two\nb.txt\n",
    );

    let binary_query = format!(
        "file:create-dir('{d}'), file:write-binary('{d}/bin','aGVsbG8='), file:read-text('{d}/bin'), file:read-binary('{d}/bin')",
        d = bin_dir
    );
    assert_stdout(&run_cli(&["--xquery", &binary_query]), "hello\naGVsbG8=\n");

    let tree_query = format!(
        "file:create-dir('{d}'), file:create-dir('{d}/sub'), file:write-text('{d}/sub/x.txt','x'), file:copy('{d}/sub/x.txt','{d}/y.txt'), file:move('{d}/y.txt','{d}/z.txt'), file:exists('{d}/z.txt'), file:delete('{d}/sub', true()), file:exists('{d}/sub')",
        d = tree_dir
    );
    assert_stdout(&run_cli(&["--xquery", &tree_query]), "true\nfalse\n");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn documented_compatibility_options_are_accepted() {
    let out = run_cli(&[
        "<x><a>1</a></x>",
        "-e",
        "//a",
        "--strict-type-checking",
        "--no-json",
        "--compressed",
        "--wait",
        "0",
        "--raw-url",
        "--dot-notation",
        "true",
        "--stdin-encoding",
        "UTF-8",
        "--output-encoding",
        "UTF-8",
        "--output-key-order",
        "document",
        "--color",
        "never",
        "--printed-json-format",
        "compact",
        "--ca-certificate",
        "missing.pem",
        "--ca-directory",
        "missing-dir",
        "--follow-exclude",
        "foo",
        "--follow-include",
        "bar",
        "--disable-no-extended-json",
        "--only-json-objects",
        "--no-extended-json",
        "--no-extended-strings",
        "--no-dot-notation",
        "--strict-namespaces",
        "--no-optimizations",
        "--deprecated-string-options",
        "--deprecated-trim-nodes",
        "--debug-arguments",
        "--trace",
        "--trace-stack",
        "--trace-context",
    ]);
    assert_stdout(&out, "1\n");
}
