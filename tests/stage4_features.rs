use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rxidel")
}

fn run_with_stdin(args: &[&str], stdin_data: Option<&str>) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args(args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.env_remove("XIDEL_OPTIONS");
    cmd.env("NO_PROXY", "127.0.0.1,localhost");
    cmd.env("no_proxy", "127.0.0.1,localhost");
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

fn run_with_stdin_bytes(args: &[&str], stdin_data: &[u8]) -> Output {
    let mut child = Command::new(bin())
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .env_remove("XIDEL_OPTIONS")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .spawn()
        .expect("spawn rxidel");
    child
        .stdin
        .take()
        .expect("stdin pipe")
        .write_all(stdin_data)
        .expect("write stdin bytes");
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

fn assert_stdout_bytes(out: &Output, expected: &[u8]) {
    assert!(
        out.status.success(),
        "command failed: {}\nstdout: {:?}\nstderr: {}",
        out.status,
        out.stdout,
        stderr(out)
    );
    assert_eq!(out.stdout, expected, "stderr: {}", stderr(out));
}

fn assert_failure(out: &Output) {
    assert!(
        !out.status.success(),
        "command unexpectedly succeeded: stdout={} stderr={}",
        stdout(out),
        stderr(out)
    );
}

fn tmp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "rxidel-stage4-test-{}-{}-{}",
        tag, nanos, n
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn query_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/").replace('\'', "''")
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

struct EchoServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl EchoServer {
    fn start() -> EchoServer {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind echo server");
        listener.set_nonblocking(true).expect("set nonblocking");
        let addr = listener.local_addr().expect("local echo addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        let join = thread::spawn(move || {
            while !stop_for_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_echo(stream);
                        break;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        EchoServer {
            addr,
            stop,
            join: Some(join),
        }
    }

    fn url(&self) -> String {
        format!("http://{}/echo", self.addr)
    }
}

impl Drop for EchoServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn handle_echo(mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut buffer = Vec::new();
    let header_end = loop {
        if let Some(pos) = find_subslice(&buffer, b"\r\n\r\n") {
            break pos;
        }
        let mut chunk = [0u8; 2048];
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "request ended before headers",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or("").split_whitespace();
    let method = request.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    let content_length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buffer[header_end + 4..].to_vec();
    while body.len() < content_length {
        let mut chunk = [0u8; 4096];
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(content_length);
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .unwrap_or("")
    };
    let response_body = format!(
        "<echo><method>{}</method><content-type>{}</content-type><body>{}</body><xtest>{}</xtest><xcli>{}</xcli></echo>",
        xml_escape(&method),
        xml_escape(header("content-type")),
        xml_escape(&String::from_utf8_lossy(&body)),
        xml_escape(header("x-test")),
        xml_escape(header("x-cli"))
    );
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/xml; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        response_body.len(),
        response_body
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()
}

#[test]
fn pattern_class_tokens_and_attribute_context() {
    assert_stdout(
        &run_with_stdin(
            &["-e", r#"<div class="beta">{.}</div>"#],
            Some(r#"<div class="alpha beta">x</div>"#),
        ),
        "x\n",
    );
    assert_failure(&run_with_stdin(
        &["-e", r#"<div class="gamma">{.}</div>"#],
        Some(r#"<div class="alpha beta">x</div>"#),
    ));

    for pattern in [
        r#"<a href="{dest:=@href}"></a>"#,
        r#"<a href="{dest:=.}"></a>"#,
        r#"<a href="{$dest}"></a>"#,
    ] {
        assert_stdout(
            &run_with_stdin(&["-e", pattern], Some(r#"<a href="/x">link</a>"#)),
            "dest := /x\n",
        );
    }
    // An empty attribute must still use the attribute context, not fall back
    // to the element's text content.
    assert_stdout(
        &run_with_stdin(&["-e", r#"<a href="{$dest}"></a>"#], Some(r#"<a href="">link</a>"#)),
        "dest := \n",
    );

    let mismatch = run_with_stdin(
        &["-e", "<x><b>{.}</b></x>"],
        Some("<x><a>1</a></x>"),
    );
    assert_failure(&mismatch);
    assert!(
        stderr(&mismatch).contains("pattern matching failed"),
        "stderr: {}",
        stderr(&mismatch)
    );
}

#[test]
fn pattern_short_read_match_text_and_element_commands() {
    assert_stdout(
        &run_with_stdin(
            &["-e", "<a><t:s>x:=text()</t:s></a>"],
            Some("<root><a>hallo</a></root>"),
        ),
        "x := hallo\n",
    );
    assert_stdout(
        &run_with_stdin(
            &[
                "-e",
                r#"<a><t:match-text starts-with="abc"/><t:s>x:=text()</t:s></a>"#,
            ],
            Some("<root><a>ab</a><a>abcd</a></root>"),
        ),
        "x := abcd\n",
    );
    assert_stdout(
        &run_with_stdin(
            &["-e", r#"<t:element t:condition="@id='b'"><t:s>x:=name()</t:s></t:element>"#],
            Some(r#"<root><a id="a"/><b id="b"/></root>"#),
        ),
        "x := b\n",
    );
}

#[test]
fn pattern_switch_else_and_custom_template_namespace() {
    let switch_input = "<div><i>one</i></div>";
    let switch_pattern = "<t:switch><b>{x:=.}</b><i>{x:=.}</i></t:switch>";
    assert_stdout(
        &run_with_stdin(&["-e", switch_pattern], Some(switch_input)),
        "x := one\n",
    );
    assert_stdout(
        &run_with_stdin(
            &["-e", "<t:switch-prioritized><b>{x:=.}</b><i>{x:=.}</i></t:switch-prioritized>"],
            Some("<div><i>one</i><b>two</b></div>"),
        ),
        "x := two\n",
    );
    assert_stdout(
        &run_with_stdin(
            &[
                "-e",
                r#"<t:if test="true()"><b>{x:=.}</b></t:if><t:else><i>{x:=.}</i></t:else>"#,
            ],
            Some("<div><b>B</b><i>I</i></div>"),
        ),
        "x := B\n",
    );
    assert_stdout(
        &run_with_stdin(
            &[
                "-e",
                r#"<div xmlns:foo="http://www.benibela.de/2011/templateparser"><foo:switch><b>{x:=.}</b><i>{x:=.}</i></foo:switch></div>"#,
            ],
            Some(switch_input),
        ),
        "x := one\n",
    );
}

#[test]
fn pattern_meta_policies_and_siblings_reorder() {
    let text_pattern = r#"<t:meta text-matching="eq"/><p>hello world<t:s>x:=.</t:s></p>"#;
    assert_failure(&run_with_stdin(
        &["-e", text_pattern],
        Some("<p>hello world again</p>"),
    ));
    assert_stdout(
        &run_with_stdin(
            &[
                "-e",
                r#"<t:meta text-matching="ends-with"/><p>again<t:s>x:=.</t:s></p>"#,
            ],
            Some("<p>hello world again</p>"),
        ),
        "x := hello world again\n",
    );

    let table = "<table><thead><tr><th>Age</th><th>Name</th></tr></thead>"
        .to_string()
        + "<tbody><tr><td>30</td><td>Alice</td></tr><tr><td>40</td><td>Bob</td></tr></tbody></table>";
    for prefix in ["t", "template"] {
        let pattern = format!(
            "<table><thead><tr><{0}:siblings-header><th>Name</th><th>Age</th></{0}:siblings-header></tr></thead>\
             <tbody><tr><{0}:siblings><td>{{name:=.}}</td><td>{{age:=.}}</td></{0}:siblings></tr>*</tbody></table>",
            prefix
        );
        assert_stdout(
            &run_with_stdin(&["-e", &pattern], Some(&table)),
            "age := 30\nname := Alice\nage := 40\nname := Bob\n",
        );
    }
}

#[test]
fn matched_text_returns_consumed_text_before_line_break() {
    for function in ["matched-text()", "x:matched-text()"] {
        let pattern = format!("<p>{{{}}}<br/></p>", function);
        assert_stdout(
            &run_with_stdin(
                &["-e", &pattern],
                Some("<p>hello <b>world</b><br/>ignored</p>"),
            ),
            "hello world\n",
        );
    }
    assert_stdout(
        &run_with_stdin(
            &["-e", "<p>{matched-text()}<br/></p>"],
            Some("<p>first line\nsecond line<br/>ignored</p>"),
        ),
        "first line\n",
    );
}

#[test]
fn multipage_variables_loops_include_and_json_page() {
    let dir = tmp_dir("multipage");
    let included = dir.join("included.xml");
    fs::write(
        &included,
        r#"<fragment><variable name="inc" value="7"/><s>log:=concat($log,":",string($inc))</s></fragment>"#,
    )
    .expect("write included template");
    let include_path = query_path(&included);
    let template = format!(
        r#"<action><variable name="i" value="0"/><variable name="log" value=""/><loop test="$i &lt; 3"><s>i:=$i+1</s><s>log:=concat($log,string($i))</s></loop><include href="{}"/></action>"#,
        include_path
    );
    assert_stdout(
        &run(&[
            "--extract-kind=multipage",
            "--extract",
            &template,
            "--xpath",
            "$log",
        ]),
        "123:7\n",
    );

    let json_file = dir.join("data.json");
    fs::write(&json_file, r#"{"name":"rxidel"}"#).expect("write JSON page");
    let json_template = format!(
        r#"<action><json url="{}"/><s>got:=string($json.name)</s></action>"#,
        query_path(&json_file)
    );
    assert_stdout(
        &run(&[
            "--extract-kind=multipage",
            "--extract",
            &json_template,
            "--xpath",
            "$got",
        ]),
        "rxidel\n",
    );
}

#[test]
fn multipage_page_headers_post_values_and_cli_http_inheritance() {
    let server = EchoServer::start();
    let template = format!(
        r#"<action><page url="{}"><header name="X-Test">hello</header><post name="a" value="1"/><post name="b">2</post></page><s>got:=concat(string(//method),"|",string(//body),"|",string(//xtest),"|",string(//xcli))</s></action>"#,
        server.url()
    );
    assert_stdout(
        &run(&[
            "--header",
            "X-Cli: yes",
            "--extract-kind=multipage",
            "--extract",
            &template,
            "--xpath",
            "$got",
        ]),
        "POST|a=1&b=2|hello|yes\n",
    );
}

#[test]
fn multipage_variable_value_is_a_literal_string() {
    for value in ["hello", "hello world"] {
        let template = format!(
            r#"<action><variable name="v" value="{}"/><s>out := $v</s></action>"#,
            value
        );
        assert_stdout(
            &run(&[
                "--extract-kind=multipage",
                "--extract",
                &template,
                "--xquery",
                "$out",
            ]),
            &format!("{}\n", value),
        );
    }
    // The literal value stays a string; arithmetic still converts it using
    // the normal weak-typing rules used by Xidel.
    assert_stdout(
        &run(&[
            "--extract-kind=multipage",
            "--extract",
            r#"<action><variable name="v" value="2"/><s>out := $v + 1</s></action>"#,
            "--xquery",
            "$out",
        ]),
        "3\n",
    );
}

#[test]
fn clear_log_removes_variable_not_only_history() {
    assert_stdout(
        &run(&[
            "-e",
            r#"a:=1, x:clear-log("a"), result := x:get("a", 99)"#,
        ]),
        "result := 99\n",
    );
    assert_stdout(
        &run(&[
            "-e",
            r#"a:=1, b:=2, x:clear-log(), result := (x:get("a", 91), x:get("b", 92))"#,
        ]),
        "result := 91\n92\n",
    );
}

#[test]
fn follow_pattern_assignments_honor_exclude_and_include() {
    let dir = tmp_dir("follow-pattern");
    fs::write(
        dir.join("index.html"),
        r#"<html><body><a href="a.html">A</a><a href="b.html">B</a></body></html>"#,
    )
    .expect("write index");
    fs::write(
        dir.join("a.html"),
        "<html><head><title>A</title></head><body>A</body></html>",
    )
    .expect("write a");
    fs::write(
        dir.join("b.html"),
        "<html><head><title>B</title></head><body>B</body></html>",
    )
    .expect("write b");
    let index = dir.join("index.html").to_string_lossy().to_string();
    let pattern = "<a>{link:=@href}</a>*";
    assert_stdout(
        &run(&[&index, "-f", pattern, "-e", "//title"]),
        "A\nB\n",
    );
    assert_stdout(
        &run(&[
            "--follow-exclude",
            "link",
            &index,
            "-f",
            pattern,
            "-e",
            "//title",
        ]),
        "",
    );
    assert_stdout(
        &run(&[
            "--follow-include",
            "link",
            &index,
            "-f",
            pattern,
            "-e",
            "//title",
        ]),
        "A\nB\n",
    );
    assert_stdout(
        &run(&[
            "--follow-include",
            "other",
            &index,
            "-f",
            pattern,
            "-e",
            "//title",
        ]),
        "",
    );
}

#[test]
fn form_multipart_enctype_sends_multipart_request() {
    let server = EchoServer::start();
    let form = format!(
        r#"<form action="{}" method="POST" enctype="multipart/form-data"><input name="title" value="hello"></form>"#,
        server.url()
    );
    let out = run(&[&form, "-f", "form(//form)", "-e", "//content-type, //body"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let body = stdout(&out);
    assert!(
        body.contains("multipart/form-data; boundary="),
        "expected multipart content type, got: {}",
        body
    );
    assert!(
        body.contains("Content-Disposition: form-data; name=\"title\""),
        "expected named form-data part, got: {}",
        body
    );
    assert!(body.contains("hello"), "missing field value: {}", body);
}

#[test]
fn output_and_stdin_encoding_and_piped_read() {
    let out = run(&["--output-encoding", "utf-16le", "-e", r#""München""#]);
    let expected: Vec<u8> = "München\n"
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    assert_stdout_bytes(&out, &expected);

    let stdin_utf16: Vec<u8> = "Hello from UTF-16"
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    assert_stdout(
        &run_with_stdin_bytes(
            &["--stdin-encoding", "utf-16le", "-", "-e", "string(.)"],
            &stdin_utf16,
        ),
        "Hello from UTF-16\n",
    );

    assert_stdout(
        &run_with_stdin(&["-e", "read()"], Some("line-from-pipe\n")),
        "line-from-pipe\n",
    );
    assert_stdout(
        &run_with_stdin(&["-e", "read(), read()"], Some("first\nsecond\n")),
        "first\nsecond\n",
    );
}

#[test]
fn printed_json_format_and_print_variables_final() {
    assert_stdout(
        &run(&["--printed-json-format", "compact", "-e", r#"{"a": [1, 2]}"#]),
        "{\"a\": [1, 2]}\n",
    );
    assert_stdout(
        &run(&["--printed-json-format", "pretty", "-e", r#"{"a": [1, 2]}"#]),
        "{\n  \"a\": [1, 2]\n}\n",
    );
    assert_stdout(
        &run(&["--print-variables", "final", "-e", "x:=1, x:=2"]),
        "x := 2\n",
    );
    assert_stdout(
        &run(&[
            "--print-variables",
            "condensed-log",
            "-e",
            "x:=1, x:=2",
        ]),
        "x := 1\nx := 2\n",
    );
}

#[test]
fn strict_type_checking_no_extended_json_and_xmlns() {
    let strict = run(&["--strict-type-checking", "--xquery", r#""1" + 2"#]);
    assert_failure(&strict);
    assert!(stderr(&strict).contains("XPTY0004"), "stderr: {}", stderr(&strict));
    assert_stdout(&run(&["--xquery", r#""1" + 2"#]), "3\n");

    let no_extended = run(&["--no-extended-json", "-e", r#"{"a":1}/a"#]);
    assert_failure(&no_extended);
    assert_stdout(&run(&["-e", r#"{"a":1}/a"#]), "1\n");

    assert_stdout(
        &run(&[
            "--xmlns",
            "ex=http://example.com/ns",
            "--xquery",
            "namespace-uri(<ex:a/>)",
        ]),
        "http://example.com/ns\n",
    );
}

#[test]
fn unicode_dates_and_window_at_variables() {
    assert_stdout(
        &run(&[
            "--xquery",
            r#"analyze-string("abc123def", "[0-9]+")"#,
        ]),
        "abc123def\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"local-name(analyze-string("abc123def", "[0-9]+")/*[local-name() = "match"])"#,
        ]),
        "match\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"normalize-unicode(codepoints-to-string((65, 778)), "NFC")"#,
        ]),
        "Å\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"format-dateTime(xs:dateTime("2020-01-02T03:04:05"), "[Y]-[M01]-[D01]")"#,
        ]),
        "2020-01-02\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"xs:date("2020-01-31") + xs:yearMonthDuration("P1M")"#,
        ]),
        "2020-02-29\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"adjust-dateTime-to-timezone(xs:dateTime("2020-01-02T03:04:05"), xs:dayTimeDuration("-PT5H"))"#,
        ]),
        "2020-01-02T03:04:05-05:00\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            r#"for tumbling window $w in (1 to 6) start at $s when $s mod 2 = 1 end at $e when $e mod 2 = 0 return string-join(for $x in $w return string($x), ",")"#,
        ]),
        "1,2\n3,4\n5,6\n",
    );
}

#[test]
fn wait_delays_subsequent_requests() {
    let first = EchoServer::start();
    let second = EchoServer::start();
    let started = Instant::now();
    assert_stdout(
        &run(&[
            "--wait",
            "0.08",
            &first.url(),
            &second.url(),
            "-e",
            "//method",
        ]),
        "GET\nGET\n",
    );
    assert!(
        started.elapsed() >= Duration::from_millis(70),
        "two requests with --wait 0.08 completed too quickly: {:?}",
        started.elapsed()
    );
}

#[test]
fn repeated_regex_cache_and_json_member_extraction_stay_correct() {
    assert_stdout(
        &run(&[
            "--xquery",
            r#"string-join(for $i in 1 to 2 return replace("abc", "abc", "X"), "|"), replace("abc", "ABC", "X", "i"), replace("abc", "ABC", "X")"#,
        ]),
        "X|X\nX\nabc\n",
    );
    let json = r#"{"items":[{"name":"a","value":2},{"name":"b","value":3}]}"#;
    assert_stdout(
        &run(&[
            "--input-format",
            "json",
            json,
            "-e",
            r#"count(jn:members(($json).items)), sum(jn:members(($json).items).value), jn:members(($json).items)[2].name"#,
        ]),
        "2\n5\nb\n",
    );
}

#[test]
fn file_module_raw_bytes_append_offsets_and_paths() {
    let dir = tmp_dir("files");
    let nested = dir.join("nested");
    fs::create_dir_all(&nested).expect("create nested directory");
    assert_stdout(
        &run(&[
            "--xquery",
            &format!("file:size('{}')", query_path(&nested)),
        ]),
        "0\n",
    );
    let temp_out = run(&["--xquery", "file:temp-dir()"]);
    assert!(temp_out.status.success(), "stderr: {}", stderr(&temp_out));
    let temp_value = stdout(&temp_out);
    let temp_path = temp_value.trim_end_matches('\n');
    assert!(
        temp_path.ends_with(std::path::MAIN_SEPARATOR),
        "file:temp-dir() must end with the native path separator: {:?}",
        temp_value
    );
    let latin1 = dir.join("latin1");
    fs::write(&latin1, [b'a', 0xE4, 0xF6, 0xFC]).expect("write Latin-1 file");
    let query = format!("file:read-text('{}')", query_path(&latin1));
    assert_stdout_bytes(
        &run(&["--xquery", &query]),
        &[b'a', 0xE4, 0xF6, 0xFC, b'\n'],
    );

    let lines = dir.join("lines");
    fs::write(&lines, b"a\nb\n\xc3\xa4\nc\nd\n\xe4\n").expect("write mixed line file");
    let query = format!(
        "file:read-text-lines('{}'), count(file:read-text-lines('{}'))",
        query_path(&lines),
        query_path(&lines)
    );
    assert_stdout_bytes(
        &run(&["--xquery", &query]),
        b"a\nb\n\xc3\xa4\nc\nd\n\xe4\n6\n",
    );

    let append = dir.join("append");
    fs::write(&append, b"").expect("write empty append file");
    let query = format!(
        "(file:append('{}', (1,2,3)), file:append('{}', (4,5,6)), file:read-text('{}'))",
        query_path(&append),
        query_path(&append),
        query_path(&append)
    );
    assert_stdout_bytes(&run(&["--xquery", &query]), b"1 2 34 5 6\n");
    assert_eq!(fs::read(&append).expect("read append file"), b"1 2 34 5 6");

    let binary = dir.join("binary");
    fs::write(&binary, b"abcdef").expect("write binary file");
    let query = format!(
        "file:write-binary('{}', xs:base64Binary('WA=='), 2), file:read-text('{}')",
        query_path(&binary),
        query_path(&binary)
    );
    assert_stdout_bytes(&run(&["--xquery", &query]), b"abXdef\n");
    assert_eq!(fs::read(&binary).expect("read binary file"), b"abXdef");

    let modified = dir.join("modified");
    fs::write(&modified, b"x").expect("write modified file");
    let query = format!(
        "let $delta := current-dateTime() - file:last-modified('{}') return $delta < xs:dayTimeDuration('PT5M')",
        query_path(&modified)
    );
    assert_stdout(&run(&["--xquery", &query]), "true\n");

    let dir_query = format!("string(file:path-to-native('{}'))", query_path(&dir));
    let native = run(&["--xquery", &dir_query]);
    assert!(native.status.success(), "stderr: {}", stderr(&native));
    let native_text = stdout(&native);
    let native_path = native_text.trim_end_matches('\n');
    assert!(
        native_path.ends_with(std::path::MAIN_SEPARATOR),
        "path-to-native should add a trailing separator for a directory: {:?}",
        native_text
    );
    assert!(
        !native_path.contains("\\\\?\\"),
        "path-to-native leaked a Windows extended-length prefix: {:?}",
        native_text
    );

    let forward = dir.to_string_lossy().replace('\\', "/");
    let uri_query = format!("string(file:path-to-uri('{}'))", query_path(&dir));
    assert_stdout(
        &run(&["--xquery", &uri_query]),
        &format!("file://{}\n", forward),
    );
}
