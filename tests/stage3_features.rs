use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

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

fn tmp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "rxidel-stage3-test-{}-{}-{}",
        tag, nanos, n
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Read one HTTP/1.x request.  Used for both the plain and TLS loopback
/// servers in this suite.
fn read_request<R: Read>(stream: &mut R) -> std::io::Result<(String, String, Vec<u8>)> {
    let mut buffer = Vec::new();
    let header_end;
    loop {
        if let Some(pos) = find_subslice(&buffer, b"\r\n\r\n") {
            header_end = pos;
            break;
        }
        if buffer.len() > 1024 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "request headers too large",
            ));
        }
        let mut chunk = [0u8; 2048];
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "connection closed before request headers",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
    }

    let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/");
    let path = target.split('?').next().unwrap_or("/").to_string();
    let content_length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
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
    Ok((method, path, body))
}

fn write_response<W: Write>(
    stream: &mut W,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &str,
) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        reason,
        content_type,
        body.len(),
        body
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()
}

struct TestServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    counts: Arc<Mutex<HashMap<String, usize>>>,
}

impl TestServer {
    fn start() -> TestServer {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
        listener
            .set_nonblocking(true)
            .expect("set listener nonblocking");
        let addr = listener.local_addr().expect("local addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        let counts = Arc::new(Mutex::new(HashMap::new()));
        let counts_for_thread = counts.clone();
        let join = thread::spawn(move || {
            while !stop_for_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let counts = counts_for_thread.clone();
                        thread::spawn(move || {
                            let _ = handle_connection(stream, counts);
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        TestServer {
            addr,
            stop,
            join: Some(join),
            counts,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    fn count(&self, path: &str) -> usize {
        *self
            .counts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(path)
            .unwrap_or(&0)
    }

    fn reset_counts(&self) {
        self.counts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    counts: Arc<Mutex<HashMap<String, usize>>>,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (method, path, body) = read_request(&mut stream)?;
    let count = {
        let mut counts = counts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = counts.entry(path.clone()).or_insert(0);
        *entry += 1;
        *entry
    };
    let body_text = String::from_utf8_lossy(&body).to_string();
    let (status, reason, body) = match path.as_str() {
        "/page" => (
            200,
            "OK",
            "<!DOCTYPE html><html><head><title>Page</title></head><body>ok</body></html>"
                .to_string(),
        ),
        "/slow" => {
            thread::sleep(Duration::from_millis(500));
            (
                200,
                "OK",
                "<!DOCTYPE html><html><head><title>Slow</title></head><body>slow</body></html>"
                    .to_string(),
            )
        }
        "/flaky" => {
            if count == 1 {
                (
                    503,
                    "Service Unavailable",
                    "<!DOCTYPE html><html><head><title>Retry</title></head><body>retry</body></html>"
                        .to_string(),
                )
            } else {
                (
                    200,
                    "OK",
                    "<!DOCTYPE html><html><head><title>OK</title></head><body>ok</body></html>"
                        .to_string(),
                )
            }
        }
        "/always503" => (
            503,
            "Service Unavailable",
            "<!DOCTYPE html><html><head><title>Bad</title></head><body>bad</body></html>"
                .to_string(),
        ),
        "/flaky-timeout" => {
            if count == 1 {
                thread::sleep(Duration::from_millis(400));
            }
            (
                200,
                "OK",
                "<!DOCTYPE html><html><head><title>OK</title></head><body>ok</body></html>"
                    .to_string(),
            )
        }
        "/echo" => (
            200,
            "OK",
            format!(
                "<html><head><title>Echo</title></head><body><div id=\"method\">{}</div><div id=\"body\">{}</div></body></html>",
                html_escape(&method),
                html_escape(&body_text)
            ),
        ),
        _ => (
            404,
            "Not Found",
            "<html><head><title>Missing</title></head><body></body></html>".to_string(),
        ),
    };
    let _ = write_response(
        &mut stream,
        status,
        reason,
        "text/html; charset=utf-8",
        &body,
    );
    Ok(())
}

struct TlsTestServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl TlsTestServer {
    #[allow(deprecated)]
    fn start(fixtures: &Path) -> TlsTestServer {
        let certificates: Vec<CertificateDer<'static>> =
            CertificateDer::pem_file_iter(fixtures.join("server-chain.pem"))
                .expect("read TLS chain")
                .collect::<Result<_, _>>()
                .expect("parse TLS chain");
        let key = PrivateKeyDer::from_pem_file(fixtures.join("server-key.pem"))
            .expect("parse TLS key");
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("use rustls default protocol versions")
                .with_no_client_auth()
                .with_single_cert(certificates, key)
                .expect("build TLS server config"),
        );
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind TLS test server");
        listener
            .set_nonblocking(true)
            .expect("set listener nonblocking");
        let addr = listener.local_addr().expect("local addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        let join = thread::spawn(move || {
            while !stop_for_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if stream.set_nonblocking(false).is_err() {
                            continue;
                        }
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let config = config.clone();
                        thread::spawn(move || {
                            if let Ok(connection) = rustls::ServerConnection::new(config) {
                                let mut tls = rustls::StreamOwned::new(connection, stream);
                                if read_request(&mut tls).is_ok() {
                                    let body = "<!DOCTYPE html><html><head><title>TLS OK</title></head><body>secure</body></html>";
                                    let _ = write_response(
                                        &mut tls,
                                        200,
                                        "OK",
                                        "text/html; charset=utf-8",
                                        body,
                                    );
                                }
                            }
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        TlsTestServer {
            addr,
            stop,
            join: Some(join),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("https://localhost:{}{}", self.addr.port(), path)
    }
}

impl Drop for TlsTestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[test]
fn http_timeout_retry_and_skip() {
    let server = TestServer::start();
    let invalid_timeout = run(&["--timeout", "0", &server.url("/page"), "-e", "//title"]);
    assert_failure(&invalid_timeout);
    assert!(stderr(&invalid_timeout).contains("positive number"));

    let slow = server.url("/slow");
    let timed_out = run(&["--timeout", "0.1", &slow, "-e", "//title"]);
    assert_failure(&timed_out);
    assert!(
        stderr(&timed_out).to_ascii_lowercase().contains("timed out"),
        "stderr: {}",
        stderr(&timed_out)
    );

    assert_stdout(
        &run(&["--timeout", "2", &server.url("/page"), "-e", "//title"]),
        "Page\n",
    );

    server.reset_counts();
    assert_stdout(
        &run(&[
            "--error-handling",
            "5xx=retry",
            "--wait",
            "0",
            &server.url("/flaky"),
            "-e",
            "//title",
        ]),
        "OK\n",
    );
    assert_eq!(server.count("/flaky"), 2);

    server.reset_counts();
    let bounded = run(&[
        "--error-handling",
        "5xx=retry",
        "--wait",
        "0",
        &server.url("/always503"),
        "-e",
        "//title",
    ]);
    assert_failure(&bounded);
    assert!(
        stderr(&bounded).contains("after 4 attempts"),
        "stderr: {}",
        stderr(&bounded)
    );
    assert_eq!(server.count("/always503"), 4);

    server.reset_counts();
    assert_stdout(
        &run(&[
            "--timeout",
            "0.1",
            "--error-handling=-3=retry",
            "--wait",
            "0",
            &server.url("/flaky-timeout"),
            "-e",
            "//title",
        ]),
        "OK\n",
    );
    assert_eq!(server.count("/flaky-timeout"), 2);

    server.reset_counts();
    assert_stdout(
        &run(&[
            "--error-handling",
            "5xx=skip",
            &server.url("/always503"),
            "-e",
            "//title",
        ]),
        "",
    );
    assert_eq!(server.count("/always503"), 1);

    let request_timeout = format!(
        "x:request({{\"url\": \"{}\", \"timeout\": 0.1}})",
        server.url("/slow")
    );
    let timed_out = run(&["--xquery", &request_timeout]);
    assert_failure(&timed_out);
    assert!(
        stderr(&timed_out).to_ascii_lowercase().contains("timed out"),
        "stderr: {}",
        stderr(&timed_out)
    );
}

#[test]
fn tls_ca_file_and_directory() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("tls");
    let server = TlsTestServer::start(&fixtures);
    let url = server.url("/");

    assert_failure(&run(&[&url, "-e", "//title"]));
    assert_stdout(
        &run(&["--no-check-certificate", &url, "-e", "//title"]),
        "TLS OK\n",
    );

    let ca_file = fixtures.join("ca.pem");
    assert_stdout(
        &run(&[
            "--ca-certificate",
            ca_file.to_str().expect("CA path"),
            &url,
            "-e",
            "//title",
        ]),
        "TLS OK\n",
    );

    let ca_dir = fixtures.join("ca-dir");
    assert_stdout(
        &run(&[
            "--ca-directory",
            ca_dir.to_str().expect("CA directory path"),
            &url,
            "-e",
            "//title",
        ]),
        "TLS OK\n",
    );

    let missing = run(&[
        "--ca-certificate",
        fixtures.join("missing.pem").to_str().expect("missing CA path"),
        &url,
        "-e",
        "//title",
    ]);
    assert_failure(&missing);
    assert!(
        stderr(&missing).contains("cannot read CA certificate file"),
        "stderr: {}",
        stderr(&missing)
    );
}

#[test]
fn output_node_indent_width() {
    let query = "<a><b><c>1</c></b></a>";
    assert_stdout(
        &run(&[
            "--xquery",
            query,
            "--output-node-format",
            "xml",
            "--output-node-indent=4",
        ]),
        "<a>\n    <b>\n        <c>1</c>\n    </b>\n</a>\n",
    );
    assert_stdout(
        &run(&[
            "--xquery",
            query,
            "--output-node-format",
            "xml",
            "--output-node-indent",
        ]),
        "<a>\n  <b>\n    <c>1</c>\n  </b>\n</a>\n",
    );
    let invalid = run(&[
        "--xquery",
        query,
        "--output-node-format",
        "xml",
        "--output-node-indent=wide",
    ]);
    assert_failure(&invalid);
    assert!(stderr(&invalid).contains("invalid indentation width"));
}

#[test]
fn in_place_updates_local_files() {
    let dir = tmp_dir("json");
    let first = dir.join("first.json");
    fs::write(&first, r#"{"a":1,"b":2}"#).expect("write first JSON");
    let out = run(&[
        first.to_str().expect("first path"),
        "--in-place",
        "-e",
        r#"map:put($json,"a",5)"#,
    ]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), "");
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&first).expect("read first JSON"))
            .expect("parse first JSON");
    assert_eq!(value["a"], 5);
    assert_eq!(value["b"], 2);

    let second = dir.join("second.json");
    fs::write(&second, r#"{"a":1,"b":2}"#).expect("write second JSON");
    let out = run(&[
        second.to_str().expect("second path"),
        "--in-place",
        "-e",
        r#"($json).a := 7"#,
    ]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&second).expect("read second JSON"))
            .expect("parse second JSON");
    assert_eq!(value["a"], 7);

    let third = dir.join("third.json");
    let fourth = dir.join("fourth.json");
    fs::write(&third, r#"{"a":1}"#).expect("write third JSON");
    fs::write(&fourth, r#"{"a":2}"#).expect("write fourth JSON");
    let out = run(&[
        third.to_str().expect("third path"),
        fourth.to_str().expect("fourth path"),
        "--in-place",
        "-e",
        r#"map:put($json,"x",9)"#,
    ]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), "");
    for path in [&third, &fourth] {
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).expect("read two-file JSON"))
                .expect("parse two-file JSON");
        assert_eq!(value["x"], 9);
    }

    let empty = dir.join("empty.json");
    fs::write(&empty, r#"{"a":1}"#).expect("write empty-output JSON");
    let out = run(&[
        empty.to_str().expect("empty path"),
        "--in-place",
        "-e",
        "()",
    ]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(fs::read_to_string(&empty).expect("read empty-output JSON"), "");
    assert_stdout(&run(&["--in-place", "-e", "1+2"]), "3\n");

    let server = TestServer::start();
    let url = server.url("/page");
    let out = run(&[&url, "--in-place", "-e", "//title"]);
    assert_failure(&out);
    assert!(
        stderr(&out).contains("cannot use --in-place with non-file input"),
        "stderr: {}",
        stderr(&out)
    );
}

#[test]
fn http_post_stdin_and_empty_body() {
    let server = TestServer::start();
    let echo = server.url("/echo");
    assert_stdout(
        &run(&[
            "--post",
            "",
            &echo,
            "-e",
            r#"concat(//div[@id='method'], ":", //div[@id='body'])"#,
        ]),
        "POST:\n",
    );
    assert_stdout(
        &run_with_stdin(
            &[
                "--post",
                "-",
                &echo,
                "-e",
                r#"concat(//div[@id='method'], ":", //div[@id='body'])"#,
            ],
            Some("TEST\n"),
        ),
        "POST:TEST\n",
    );
    assert_stdout(
        &run_with_stdin(
            &["--method", "-", &echo, "-e", r#"//div[@id='method']"#],
            Some("options\n"),
        ),
        "OPTIONS\n",
    );
}
