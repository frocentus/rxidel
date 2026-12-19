//! Local HTTP contract tests for documented fetch/follow/HTTP behavior.
//!
//! The upstream test suite contains network cases, but those depend on live
//! external services and are intentionally not part of the default run.  This
//! file starts a tiny loopback HTTP server so the documented HTTP features can
//! still be tested deterministically: globals, headers, POST data, forms,
//! cookies, redirects, error handling, downloads, JSON responses, `x:request`
//! and request diagnostics.

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

struct Server {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
        listener.set_nonblocking(true).expect("set nonblocking");
        let addr = listener.local_addr().expect("local addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        let join = thread::spawn(move || {
            while !stop_for_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Err(_error) = handle_connection(stream) {
                            // The test server is intentionally tiny; a broken
                            // client connection should not terminate its loop.
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => {
                        // Accept can report transient connection errors on
                        // Windows; keep serving while the test owns the server.
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        });
        Server {
            addr,
            stop,
            join: Some(join),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> &'a str {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
        .unwrap_or("")
}

#[allow(clippy::type_complexity)]
fn read_request(
    stream: &mut TcpStream,
) -> std::io::Result<(String, String, Vec<(String, String)>, Vec<u8>)> {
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
        let mut chunk = [0u8; 4096];
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "connection closed before request headers",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
    }

    let header_text = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().unwrap_or("").to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/");
    let path = target.split('?').next().unwrap_or("/").to_string();

    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }

    if header(&headers, "expect").eq_ignore_ascii_case("100-continue") {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        stream.flush()?;
    }

    let mut body = buffer[header_end + 4..].to_vec();
    if header(&headers, "transfer-encoding")
        .to_ascii_lowercase()
        .contains("chunked")
    {
        body = read_chunked_body(stream, body)?;
    } else {
        let content_length = header(&headers, "content-length")
            .parse::<usize>()
            .unwrap_or(0);
        while body.len() < content_length {
            let mut chunk = [0u8; 8192];
            let read = stream.read(&mut chunk)?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read]);
        }
        body.truncate(content_length);
    }

    Ok((method, path, headers, body))
}

fn read_chunked_body(stream: &mut TcpStream, mut data: Vec<u8>) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = loop {
            if let Some(pos) = find_subslice(&data, b"\r\n") {
                break pos;
            }
            let mut chunk = [0u8; 4096];
            let read = stream.read(&mut chunk)?;
            if read == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed in chunk metadata",
                ));
            }
            data.extend_from_slice(&chunk[..read]);
        };
        let line = String::from_utf8_lossy(&data[..line_end]).to_string();
        let size_text = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid chunk size")
        })?;
        data.drain(..line_end + 2);
        if size == 0 {
            break;
        }
        while data.len() < size + 2 {
            let mut chunk = [0u8; 4096];
            let read = stream.read(&mut chunk)?;
            if read == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed in chunk data",
                ));
            }
            data.extend_from_slice(&chunk[..read]);
        }
        out.extend_from_slice(&data[..size]);
        data.drain(..size + 2);
    }
    Ok(out)
}

fn handle_connection(mut stream: TcpStream) -> std::io::Result<()> {
    // On Windows an accepted socket can inherit the listener's non-blocking
    // mode, which makes reads return WSAEWOULDBLOCK instead of waiting.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (method, path, headers, body) = read_request(&mut stream)?;
    let body_text = String::from_utf8_lossy(&body).to_string();

    let (status, reason, content_type, mut extra_headers, response_body) = match path.as_str() {
        "/page" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            Vec::new(),
            "<!DOCTYPE html><html><head><title>Page</title></head><body><a href=\"/next\">n1</a><a href=\"/next\">n2</a></body></html>".to_string(),
        ),
        "/next" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            Vec::new(),
            "<!DOCTYPE html><html><head><title>Next</title></head><body><a href=\"/end\">end</a></body></html>".to_string(),
        ),
        "/end" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            Vec::new(),
            "<!DOCTYPE html><html><head><title>End</title></head><body></body></html>".to_string(),
        ),
        "/postpage" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            Vec::new(),
            "<html><head><title>PostPage</title></head><body><a href=\"/echo\">echo</a></body></html>".to_string(),
        ),
        "/json" => (
            200,
            "OK",
            "application/json",
            Vec::new(),
            "{\"value\":42,\"items\":[1,2,3]}".to_string(),
        ),
        "/form" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            Vec::new(),
            "<html><head><title>Form</title></head><body><form action=\"/submit\" method=\"post\"><input name=\"user\" value=\"alice\"><input name=\"role\" value=\"reader\"></form></body></html>".to_string(),
        ),
        "/submit" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            Vec::new(),
            format!(
                "<html><head><title>Submit:{}</title></head><body></body></html>",
                html_escape(&body_text)
            ),
        ),
        "/echo" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            Vec::new(),
            format!(
                "<html><head><title>Echo</title></head><body><div id=\"method\">{}</div><div id=\"body\">{}</div><div id=\"x-test\">{}</div><div id=\"user-agent\">{}</div><div id=\"cookie\">{}</div></body></html>",
                html_escape(&method),
                html_escape(&body_text),
                html_escape(header(&headers, "x-test")),
                html_escape(header(&headers, "user-agent")),
                html_escape(header(&headers, "cookie"))
            ),
        ),
        "/status404" => (
            404,
            "Not Found",
            "text/html; charset=utf-8",
            Vec::new(),
            "<html><head><title>Missing</title></head><body></body></html>".to_string(),
        ),
        "/set-cookie" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            vec![("Set-Cookie", "session=abc; Path=/; HttpOnly".to_string())],
            "<html><head><title>CookieSet</title></head><body><a href=\"/cookie-check\">check</a></body></html>".to_string(),
        ),
        "/cookie-check" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            Vec::new(),
            format!(
                "<html><head><title>Cookie:{}</title></head><body></body></html>",
                html_escape(header(&headers, "cookie"))
            ),
        ),
        "/redirect" => (
            302,
            "Found",
            "text/html; charset=utf-8",
            vec![("Location", "/next".to_string())],
            String::new(),
        ),
        "/download" => (
            200,
            "OK",
            "text/plain; charset=utf-8",
            Vec::new(),
            "download-body".to_string(),
        ),
        _ => (
            404,
            "Not Found",
            "text/html; charset=utf-8",
            Vec::new(),
            "<html><head><title>NotFound</title></head><body></body></html>".to_string(),
        ),
    };
    let _ = &mut extra_headers;

    let mut response = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        status,
        reason,
        content_type,
        response_body.len()
    );
    for (name, value) in extra_headers.drain(..) {
        response.push_str(&format!("{}: {}\r\n", name, value));
    }
    response.push_str("\r\n");
    stream.write_all(response.as_bytes())?;
    stream.write_all(response_body.as_bytes())?;
    stream.flush()
}

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rxidel")
}

fn run_http(args: &[&str]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args(args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(Stdio::null());
    cmd.env_remove("XIDEL_OPTIONS");
    cmd.env("NO_PROXY", "127.0.0.1,localhost");
    cmd.env("no_proxy", "127.0.0.1,localhost");
    cmd.spawn()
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

fn assert_stdout(out: &Output, expected: &str) {
    assert!(out.status.success(), "stderr: {}", stderr(out));
    assert_eq!(stdout(out), expected, "stderr: {}", stderr(out));
}

fn tmp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("rxidel-http-test-{}-{}-{}", tag, nanos, n));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn http_fetch_follow_globals_json_and_redirects() {
    let server = Server::start();
    let page = server.url("/page");

    let expr = "($url, $host, $path, contains($raw, \"Page\"), contains(string-join($headers, \" \"), \"text/html\"))";
    assert_stdout(
        &run_http(&[&page, "-e", expr]),
        &format!(
            "{}\n{}\n/page\ntrue\ntrue\n",
            page,
            server.addr.ip()
        ),
    );

    assert_stdout(
        &run_http(&[&page, "-f", "//a", "-e", "//title"]),
        "Next\n",
    );
    assert_stdout(
        &run_http(&[
            &page,
            "-f",
            "//a",
            "-e",
            "//title",
            "--allow-repetitions",
        ]),
        "Next\nNext\n",
    );
    assert_stdout(
        &run_http(&[&page, "-e", "//title", "-f", "//a"]),
        "Page\nNext\nEnd\n",
    );
    assert_stdout(
        &run_http(&[
            &page,
            "-e",
            "//title",
            "--follow-level",
            "1",
            "-f",
            "//a",
        ]),
        "Page\nNext\n",
    );

    let redirect = server.url("/redirect");
    assert_stdout(
        &run_http(&[&redirect, "-e", "$url, //title"]),
        &format!("{}\nNext\n", server.url("/next")),
    );

    assert_stdout(
        &run_http(&[
            &server.url("/json"),
            "-e",
            "$json(\"value\"), count(($json).items?*)",
        ]),
        "42\n3\n",
    );
}

#[test]
fn http_post_headers_forms_errors_and_download() {
    let server = Server::start();

    let echo = server.url("/echo");
    let out = run_http(&[
        "-d",
        "a=b",
        "-X",
        "POST",
        "-H",
        "X-Test: hi",
        "-A",
        "rxtest",
        &echo,
        "-e",
        "//div[@id='method'], //div[@id='body'], //div[@id='x-test'], //div[@id='user-agent']",
    ]);
    assert_stdout(&out, "POST\na=b\nhi\nrxtest\n");

    let form = server.url("/form");
    assert_stdout(
        &run_http(&[
            &form,
            "-f",
            "form((//form)[1], {'user':'bob'})",
            "-e",
            "//title",
        ]),
        "Submit:user=bob&role=reader\n",
    );

    let multipart = run_http(&["-F", "a=b", &echo, "-e", "//div[@id='body']"]);
    assert!(multipart.status.success(), "stderr: {}", stderr(&multipart));
    let multipart_text = stdout(&multipart);
    assert!(
        multipart_text.contains("name=\"a\""),
        "multipart body: {}",
        multipart_text
    );
    assert!(
        multipart_text.contains("\n\nb\n"),
        "multipart body: {}",
        multipart_text
    );

    // Upstream issue #86: headers and cookies supplied on the command line did
    // not reach followed requests. In rxidel each follow captures the current
    // request options, so explicit headers are applied to the followed request.
    let header_page = format!(
        "<html><head><title>Headers</title></head><body><a href=\"{}\">echo</a></body></html>",
        server.url("/echo")
    );
    assert_stdout(
        &run_http(&[
            "-H",
            "X-Test: follow",
            "-H",
            "Cookie: manual=1",
            &header_page,
            "-f",
            "//a",
            "-e",
            "//div[@id='x-test'], //div[@id='cookie']",
        ]),
        "follow\nmanual=1\n",
    );

    // Method, body and User-Agent are captured with the follow as well.
    assert_stdout(
        &run_http(&[
            "-X",
            "POST",
            "-d",
            "page=1",
            "-A",
            "follow-agent",
            &server.url("/postpage"),
            "-f",
            "//a",
            "-e",
            "//div[@id='method'], //div[@id='body'], //div[@id='user-agent']",
        ]),
        "POST\npage=1\nfollow-agent\n",
    );

    let missing = server.url("/status404");
    let out = run_http(&[&missing, "-e", "//title"]);
    assert!(!out.status.success());
    assert_stdout(
        &run_http(&["--error-handling", "404=accept", &missing, "-e", "//title"]),
        "Missing\n",
    );

    let dir = tmp_dir("download");
    let destination = dir.join("page.txt");
    let destination_s = destination.to_string_lossy().to_string();
    let download = server.url("/download");
    let out = run_http(&[&download, "--download", &destination_s]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(fs::read_to_string(&destination).unwrap(), "download-body");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn http_cookies_request_helper_and_received_headers() {
    let server = Server::start();

    assert_stdout(
        &run_http(&[
            &server.url("/set-cookie"),
            "-f",
            "//a",
            "-e",
            "//title",
        ]),
        "Cookie:session=abc\n",
    );

    // Upstream issue #126/#118: exchange cookies with curl's Netscape HTTP
    // Cookie File format. Save the HttpOnly cookie set by /set-cookie, verify
    // the file shape, then load it back and send it to /cookie-check.
    let dir = tmp_dir("cookies");
    let cookie_file = dir.join("cookies.txt");
    let cookie_file_s = cookie_file.to_string_lossy().to_string();

    // Load a manually written curl-format line (not produced by our saver)
    // with a persistent expiry to verify independent import semantics.
    fs::write(
        &cookie_file,
        "# Netscape HTTP Cookie File\n127.0.0.1\tFALSE\t/\tFALSE\t4102444800\tmanual\tvalue\n",
    )
    .unwrap();
    assert_stdout(
        &run_http(&[
            "--load-cookies",
            &cookie_file_s,
            &server.url("/cookie-check"),
            "-e",
            "//title",
        ]),
        "Cookie:manual=value\n",
    );

    let out = run_http(&[
        "--save-cookies",
        &cookie_file_s,
        &server.url("/set-cookie"),
        "-e",
        "//title",
    ]);
    assert_stdout(&out, "CookieSet\n");
    let saved = fs::read_to_string(&cookie_file).unwrap_or_default();
    assert!(
        saved.starts_with("# Netscape HTTP Cookie File"),
        "cookie file: {}",
        saved
    );
    assert!(
        saved.contains("#HttpOnly_127.0.0.1\tFALSE\t/\tFALSE\t0\tsession\tabc"),
        "cookie file: {}",
        saved
    );
    assert_stdout(
        &run_http(&[
            "--load-cookies",
            &cookie_file_s,
            &server.url("/cookie-check"),
            "-e",
            "//title",
        ]),
        "Cookie:session=abc\n",
    );
    let _ = fs::remove_dir_all(&dir);

    // Upstream issue #118: cookies obtained by x:request must remain available
    // to later x:request calls in the same run. All requests share the store.
    let query = format!(
        "let $first := x:request('{}'), $second := x:request('{}') return $second('raw')",
        server.url("/set-cookie"),
        server.url("/cookie-check")
    );
    let out = run_http(&["--xquery", &query]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(
        stdout(&out).contains("Cookie:session=abc"),
        "stdout: {}",
        stdout(&out)
    );

    let expr = format!(
        "let $r := x:request('{}') return ($r('status'), $r('json')('value'), contains(string-join($r('headers'), ' '), 'application/json'))",
        server.url("/json")
    );
    assert_stdout(&run_http(&["-e", &expr]), "200\n42\ntrue\n");

    let out = run_http(&[
        &server.url("/json"),
        "-e",
        "$json(\"value\")",
        "--print-received-headers",
    ]);
    assert_stdout(&out, "42\n");
    assert!(
        stderr(&out).to_ascii_lowercase().contains("content-type"),
        "stderr: {}",
        stderr(&out)
    );
}
