use std::io::Write;
use std::process::{Command, Output, Stdio};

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

fn assert_stdout(out: &Output, expected: &str) {
    assert!(
        out.status.success(),
        "command failed: {}\nstdout: {}\nstderr: {}",
        out.status,
        stdout(out),
        stderr(out)
    );
    assert_eq!(stdout(out), expected, "stderr: {}", stderr(out));
}

fn assert_failure(out: &Output) {
    assert!(
        !out.status.success(),
        "command unexpectedly succeeded: stdout={} stderr={}",
        stdout(out),
        stderr(out)
    );
}

#[test]
fn flwor_group_by_and_typeswitch() {
    assert_stdout(
        &run(&[
            "--xquery",
            r#"for $x in (1,2,3,4) let $m := $x mod 2 group by $m order by $m return concat($m, ":", string-join($x ! string(.), ","))"#,
        ]),
        "0:2,4\n1:1,3\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"for $x in (1,1,2) let $g := $x group by $g order by $g return $g"#,
        ]),
        "1\n2\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"for $x in (1,2,3,4) group by $k := $x mod 2, $j := $x > 2 order by $k, $j return string-join(($k, $j), ":")"#,
        ]),
        "0:false\n0:true\n1:false\n1:true\n",
    );

    assert_stdout(
        &run(&[
            "--xquery",
            r#"for $x in (1,"a",<e/>) return typeswitch($x) case xs:integer return "int" case xs:string return "str" case element() return "elem" default return "other""#,
        ]),
        "int\nstr\nelem\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"typeswitch (1,2) case $v as xs:integer+ return concat("ints:", count($v)) case xs:string return "str" default $v return "other""#,
        ]),
        "ints:2\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"for $x in (1, "a") return typeswitch($x) case xs:integer return "int" default $v return concat("default:", $v)"#,
        ]),
        "int\ndefault:a\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"string-join((string(() instance of empty-sequence()), string(<a/> instance of element()), string(1 instance of xs:string)), ",")"#,
        ]),
        "true,true,false\n",
    );
}

#[test]
fn namespace_aware_queries_and_constructors() {
    let xml = r#"<root xmlns="urn:d" xmlns:a="urn:a"><a:item>1</a:item><item>2</item></root>"#;
    assert_stdout(
        &run_with_stdin(
            &[
                "--xquery",
                r#"declare namespace a = "urn:a"; string(//a:item)"#,
                "-",
            ],
            Some(xml),
        ),
        "1\n",
    );
    assert_stdout(
        &run_with_stdin(
            &[
                "--xquery",
                r#"declare default element namespace "urn:d"; string(//item)"#,
                "-",
            ],
            Some(xml),
        ),
        "2\n",
    );
    assert_stdout(
        &run_with_stdin(&["--xquery", "count(//item)", "-"], Some(xml)),
        "2\n",
    );
    assert_failure(&run_with_stdin(
        &["--xquery", "//x:item", "-"],
        Some(xml),
    ));

    assert_stdout(
        &run(&[
            "--xquery",
            r#"declare namespace p = "urn:x"; string(namespace-uri(<p:a/>)), local-name(<p:a/>)"#,
        ]),
        "urn:x\na\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"declare default element namespace "urn:x"; string(namespace-uri(<a/>))"#,
        ]),
        "urn:x\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"string(namespace-uri(<p:a xmlns:p="urn:y"/>))"#,
        ]),
        "urn:y\n",
    );
}

#[test]
fn prolog_declarations_and_static_context() {
    assert_stdout(
        &run(&[
            "--xquery",
            r#"declare context item := <a><b>42</b></a>; string(/a/b)"#,
        ]),
        "42\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"declare base-uri "https://example.org/base/"; string-join((string(static-base-uri()), string(resolve-uri("x"))), "|")"#,
        ]),
        "https://example.org/base/|https://example.org/base/x\n",
    );
    let stripped = run(&[
        "--xquery",
        r#"declare boundary-space strip; <a>  <b/>  </a>"#,
        "--output-format",
        "xml",
    ]);
    assert_stdout(
        &stripped,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<a><b/></a>\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"declare boundary-space preserve; <a>  <b/>  </a>"#,
            "--output-format",
            "xml",
        ]),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<a>  <b/>  </a>\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"declare default function namespace "http://www.w3.org/2005/xpath-functions"; declare ordering ordered; declare construction strip; declare copy-namespaces preserve, inherit; declare option output:method "xml"; declare decimal-format df; 1+2"#,
        ]),
        "3\n",
    );
}

#[test]
fn version_and_extension_modes() {
    assert_stdout(
        &run(&["--xquery", r#"xquery version "1.0"; 1+2"#]),
        "3\n",
    );
    assert_failure(&run(&[
        "--xquery",
        r#"xquery version "1.0"; $x := 1"#,
    ]));
    assert_stdout(
        &run(&["--xquery", r#"xquery version "1.0"; true"#]),
        "",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"xquery version "1.0-xidel"; $x := 1"#,
        ]),
        "x := 1\n",
    );
    let jsoniq = run(&[
        "--xquery",
        r#"xquery version "1.0-jsoniq"; {"a":1}"#,
    ]);
    assert!(jsoniq.status.success(), "stderr: {}", stderr(&jsoniq));
    assert!(stdout(&jsoniq).contains("\"a\": 1"));
    assert_failure(&run(&[
        "--xquery",
        r#"xquery version "1.0"; [1,2]"#,
    ]));
    assert_stdout(
        &run(&[
            "--xquery",
            r#"xquery version "3.1"; array:size([1,2])"#,
        ]),
        "2\n",
    );

    assert_failure(&run(&["--xquery1", r#"$x := 1"#]));
    assert_stdout(&run(&["--xquery1", "1+2"]), "3\n");
    assert_failure(&run(&[
        "--no-extended-strings",
        "--xquery",
        r#"x"abc""#,
    ]));
    assert_failure(&run(&["--no-json", "--xquery", r#"{"a":1}"#]));
    assert_failure(&run(&["--no-json", "--xquery", "[1,2]"]));
    assert_failure(&run(&[
        "--dot-notation=off",
        "--xquery",
        r#"let $o := {"a":1} return $o.a"#,
    ]));
    assert_stdout(
        &run(&[
            "--dot-notation=on",
            "--xquery",
            r#"let $o := {"a":1} return $o.a"#,
        ]),
        "1\n",
    );
}

#[test]
fn selected_standard_functions() {
    assert_stdout(
        &run(&[
            "--xquery",
            r#"array:size(map:find(map {"a":1,"b":map{"a":2},"c":[map{"a":3}]}, "a"))"#,
        ]),
        "3\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"string-join(array:flatten(array:for-each-pair([1,2,3], [10,20], function($a,$b){$a+$b})) ! string(.), ",")"#,
        ]),
        "11,22\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"string-join((string(unparsed-text-available('tests/upstream_corpus/tests/a.xml')), string(unparsed-text-available('tests/upstream_corpus/tests/no-such-file'))), ",")"#,
        ]),
        "true,false\n",
    );
}
