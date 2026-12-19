//! Loopback HTTP endpoint used by the ported upstream network cases.
//!
//! The upstream tests call `xidelecho.php` and `xidelecho.pl` on a public
//! server.  This mock reproduces the parts of those endpoints that the
//! converted cases inspect, and provides a few small fixture pages so the
//! network cases can run without live external services.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub struct MockServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl MockServer {
    pub fn start() -> MockServer {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind upstream mock server");
        listener
            .set_nonblocking(true)
            .expect("set mock listener nonblocking");
        let addr = listener.local_addr().expect("mock local addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        let join = thread::spawn(move || {
            while !stop_for_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_connection(stream);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => {
                        // Windows can report transient accept errors; keep the
                        // server alive for the rest of the compatibility run.
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        });
        MockServer {
            addr,
            stop,
            join: Some(join),
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn host(&self) -> String {
        self.addr.ip().to_string()
    }
}

impl Drop for MockServer {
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
        if buffer.len() > 2 * 1024 * 1024 {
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
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let (method, path, headers, body) = read_request(&mut stream)?;
    let body_text = String::from_utf8_lossy(&body).to_string();

    let (status, reason, content_type, response_body) = match path.as_str() {
        "/" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            "<html><head><title>Example</title></head><body>example</body></html>".to_string(),
        ),
        "/invalid" => (
            404,
            "Not Found",
            "text/html; charset=utf-8",
            "<html><head><title>invalid</title></head></html>".to_string(),
        ),
        "/google.de" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            "<html><head><title>Google</title></head><body>google</body></html>".to_string(),
        ),
        "/test/reddit/index.html" => (
            200,
            "OK",
            "text/html; charset=utf-8",
            "<html><head><title>reddit</title></head><body>reddit</body></html>".to_string(),
        ),
        "/xidelecho.php" => (
            200,
            "OK",
            "text/xml; charset=utf-8",
            format!(
                "<xml>\n<meth>{}</meth>\n<raw>{}</raw>\n</xml>\n",
                method, body_text
            ),
        ),
        "/cgi-bin/xidelecho.pl" => (
            200,
            "OK",
            "text/xml; charset=utf-8",
            format!(
                "<xml><meth>{}</meth>\n<raw>{}</raw><env><CONTENT_TYPE>{}</CONTENT_TYPE>\n<HTTP_FOOBAR>{}</HTTP_FOOBAR>\n</env></xml>\n",
                method,
                body_text,
                header(&headers, "content-type"),
                header(&headers, "foobar")
            ),
        ),
        _ => (
            404,
            "Not Found",
            "text/html; charset=utf-8",
            "<html><head><title>not found</title></head></html>".to_string(),
        ),
    };

    let response = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        reason,
        content_type,
        response_body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.write_all(response_body.as_bytes())?;
    stream.flush()
}
