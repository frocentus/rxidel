//! HTTP support built on reqwest's blocking client.

use std::fs;
use std::io::Read;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use encoding_rs::Encoding;
use cookie_store::{CookieDomain, CookieExpiration, CookieStore as CookieJar, RawCookie};
use reqwest::blocking::{Client, ClientBuilder, RequestBuilder};
use reqwest::cookie::CookieStore;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::Method;
use url::Url;

#[derive(Clone, Debug, Default)]
pub struct FormField {
    pub name: String,
    pub value: String,
    pub is_file: bool,
    pub filename: Option<String>,
    pub content_type: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct RequestOptions {
    pub method: Option<String>,
    pub post_data: Option<String>,
    pub headers: Vec<(String, String)>,
    pub form: Vec<FormField>,
    pub user_agent: Option<String>,
    pub allow_insecure: bool,
    pub proxy: Option<String>,
    pub timeout_seconds: Option<f64>,
    pub ca_certificate: Option<String>,
    pub ca_directory: Option<String>,
    pub follow_redirects: bool,
    pub wait_seconds: Option<f64>,
    pub compressed: bool,
    pub raw_url: bool,
    pub error_handling: Option<String>,
}

impl RequestOptions {
    pub fn effective_method(&self) -> String {
        self.method
            .as_deref()
            .filter(|method| !method.is_empty())
            .unwrap_or_else(|| {
                if self.post_data.is_some() || !self.form.is_empty() {
                    "POST"
                } else {
                    "GET"
                }
            })
            .to_ascii_uppercase()
    }

    /// Identity of a request for Xidel's global duplicate-request filter.
    /// Upstream compares URL, method, body data, headers and multipart data;
    /// the caller prefixes the request URL.
    pub fn request_key(&self) -> String {
        let mut key = String::new();
        let mut field = |label: &str, value: &str| {
            key.push_str(label);
            key.push('\0');
            key.push_str(value);
            key.push('\0');
        };
        field("method", &self.effective_method());
        if let Some(data) = &self.post_data {
            field("data", data);
        }
        for (name, value) in &self.headers {
            field("header-name", name);
            field("header-value", value);
        }
        for form in &self.form {
            field("form-name", &form.name);
            field("form-value", &form.value);
            field("form-file", if form.is_file { "1" } else { "0" });
            if let Some(filename) = &form.filename {
                field("form-filename", filename);
            }
            if let Some(content_type) = &form.content_type {
                field("form-content-type", content_type);
            }
        }
        if let Some(user_agent) = &self.user_agent {
            field("user-agent", user_agent);
        }
        key
    }

    pub fn merge_from_object(&mut self, props: &[(String, crate::value::Sequence)]) {
        use crate::value::Sequence;
        let first_string = |name: &str| -> Option<String> {
            props
                .iter()
                .find(|(k, _)| k == name)
                .and_then(|(_, v)| v.first())
                .map(|i| i.string_value())
        };
        if let Some(url) = first_string("url") {
            self.post_data = props
                .iter()
                .find(|(k, _)| k == "url")
                .map(|_| url.clone())
                .or(self.post_data.clone());
            // The url itself is handled by the caller; we only store request
            // modifiers here.  `post` means form-urlencoded body.
        }
        if let Some(p) = props.iter().find(|(k, _)| k == "post" || k == "data" || k == "body") {
            let s = p
                .1
                .iter()
                .map(|i| i.string_value())
                .collect::<Vec<_>>()
                .join("&");
            self.post_data = Some(s);
        }
        if let Some(p) = props.iter().find(|(k, _)| k == "method") {
            self.method = Some(p.1.iter().map(|i| i.string_value()).collect::<Vec<_>>().join(""));
        }
        if let Some(p) = props.iter().find(|(k, _)| k == "headers" || k == "header") {
            for (k, v) in p.1.iter().map(|i| i.string_value()).filter_map(|s| {
                s.split_once(':').map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
            }) {
                self.headers.push((k, v));
            }
            // Also accept an object of headers.
            if let Some(crate::value::Item::Object(entries)) = p.1.first() {
                for (k, v) in entries {
                    self.headers.push((k.clone(), v.first().map(|i| i.string_value()).unwrap_or_default()));
                }
            }
        }
        if let Some(p) = props.iter().find(|(k, _)| k == "user-agent" || k == "user_agent") {
            self.user_agent = Some(p.1.first().map(|i| i.string_value()).unwrap_or_default());
        }
        if let Some(p) = props.iter().find(|(k, _)| k == "error-handling") {
            self.error_handling = Some(p.1.first().map(|i| i.string_value()).unwrap_or_default());
        }
        if let Some(p) = props.iter().find(|(k, _)| k == "timeout") {
            if let Ok(seconds) = p.1.first().map(|i| i.string_value()).unwrap_or_default().trim().parse::<f64>() {
                if seconds.is_finite() && seconds > 0.0 {
                    self.timeout_seconds = Some(seconds);
                }
            }
        }
        if let Some(p) = props
            .iter()
            .find(|(k, _)| k == "ca-certificate" || k == "ca_certificate")
        {
            self.ca_certificate = Some(p.1.first().map(|i| i.string_value()).unwrap_or_default());
        }
        if let Some(p) = props
            .iter()
            .find(|(k, _)| k == "ca-directory" || k == "ca_directory")
        {
            self.ca_directory = Some(p.1.first().map(|i| i.string_value()).unwrap_or_default());
        }
        let _: Option<Sequence> = None;
    }
}

/// Maximum number of retries performed for one request after the initial
/// attempt.  Retry rules are bounded so a permanently failing URL cannot make
/// the process hang indefinitely (upstream issue #104).
pub const MAX_RETRIES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorAction {
    Accept,
    Retry,
    Skip,
    Abort,
    Ignore,
}

impl ErrorAction {
    fn parse(text: &str) -> Option<ErrorAction> {
        Some(match text.trim().to_ascii_lowercase().as_str() {
            "accept" => ErrorAction::Accept,
            "retry" => ErrorAction::Retry,
            "skip" => ErrorAction::Skip,
            "abort" => ErrorAction::Abort,
            "ignore" => ErrorAction::Ignore,
            _ => return None,
        })
    }
}

fn code_matches(pattern: &str, code: &str) -> bool {
    let pattern = pattern.trim().to_ascii_lowercase();
    if pattern == "*" {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return code.starts_with(prefix);
    }
    let pattern_chars: Vec<char> = pattern.chars().collect();
    let code_chars: Vec<char> = code.chars().collect();
    if pattern_chars.len() != code_chars.len() {
        return false;
    }
    pattern_chars
        .iter()
        .zip(code_chars.iter())
        .all(|(want, got)| (*want == 'x' && got.is_ascii_digit()) || want == got)
}

/// Resolve the first matching `pattern=action` rule.  Patterns may use `x`
/// digits as wildcards (`4xx`, `xxx`) or `*` for any code.  Transport failures
/// are represented by the codes `-3` (timeout) and `-1` (other failures).
pub fn error_action_for_code(rules: Option<&str>, code: &str) -> Option<ErrorAction> {
    let rules = rules?;
    for rule in rules.split(',') {
        let rule = rule.trim();
        if rule.is_empty() {
            continue;
        }
        let Some((pattern, action)) = rule.split_once('=') else {
            continue;
        };
        if code_matches(pattern, code) {
            if let Some(action) = ErrorAction::parse(action) {
                return Some(action);
            }
        }
    }
    None
}

fn retry_delay(opts: &RequestOptions) {
    if let Some(wait) = opts.wait_seconds {
        if wait > 0.0 && wait.is_finite() {
            std::thread::sleep(Duration::from_secs_f64(wait));
        }
    }
}

fn certificate_file(path: &str) -> Result<Vec<reqwest::Certificate>, String> {
    let bytes = fs::read(path)
        .map_err(|e| format!("cannot read CA certificate file `{}`: {}", path, e))?;
    if bytes.is_empty() {
        return Err(format!("CA certificate file `{}` is empty", path));
    }
    let text = String::from_utf8_lossy(&bytes);
    if text.contains("-----BEGIN CERTIFICATE-----") {
        reqwest::Certificate::from_pem_bundle(&bytes)
            .map_err(|e| format!("cannot parse CA certificate file `{}`: {}", path, e))
    } else {
        reqwest::Certificate::from_der(&bytes)
            .map(|cert| vec![cert])
            .map_err(|e| format!("cannot parse CA certificate file `{}`: {}", path, e))
    }
}

fn certificate_directory(path: &str) -> Result<Vec<reqwest::Certificate>, String> {
    let entries = fs::read_dir(path)
        .map_err(|e| format!("cannot read CA certificate directory `{}`: {}", path, e))?;
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| {
            format!("cannot read CA certificate directory `{}`: {}", path, e)
        })?;
        let file = entry.path();
        if !file.is_file() {
            continue;
        }
        let lower = file.to_string_lossy().to_ascii_lowercase();
        if lower.ends_with(".pem")
            || lower.ends_with(".crt")
            || lower.ends_with(".cer")
            || lower.ends_with(".der")
        {
            files.push(file);
        }
    }
    files.sort();
    if files.is_empty() {
        return Err(format!(
            "no CA certificate files (*.pem, *.crt, *.cer, *.der) found in `{}`",
            path
        ));
    }
    let mut certificates = Vec::new();
    for file in files {
        certificates.extend(certificate_file(&file.to_string_lossy())?);
    }
    Ok(certificates)
}

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub content_type: Option<String>,
    pub bytes: Vec<u8>,
    pub set_cookies: Vec<String>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Default)]
struct SharedCookieStore {
    inner: Mutex<CookieJar>,
}

impl SharedCookieStore {
    fn lock(&self) -> MutexGuard<'_, CookieJar> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn insert_cookie(&self, cookie: RawCookie<'static>, url: &Url) {
        self.lock().store_response_cookies(std::iter::once(cookie), url);
    }
}

impl CookieStore for SharedCookieStore {
    fn set_cookies(
        &self,
        cookie_headers: &mut dyn Iterator<Item = &HeaderValue>,
        url: &Url,
    ) {
        let parsed: Vec<RawCookie<'static>> = cookie_headers
            .filter_map(|value| {
                let text = value.to_str().ok()?;
                RawCookie::parse(text.to_string()).ok()
            })
            .collect();
        if !parsed.is_empty() {
            self.lock()
                .store_response_cookies(parsed.into_iter(), url);
        }
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        let store = self.lock();
        let pairs: Vec<String> = store
            .get_request_values(url)
            .map(|(name, value)| format!("{}={}", name, value))
            .collect();
        if pairs.is_empty() {
            None
        } else {
            HeaderValue::from_str(&pairs.join("; ")).ok()
        }
    }
}

pub struct HttpClient {
    store: Arc<SharedCookieStore>,
    last_request: Mutex<Option<std::time::Instant>>,
}

impl Default for HttpClient {
    fn default() -> Self {
        HttpClient {
            store: Arc::new(SharedCookieStore::default()),
            last_request: Mutex::new(None),
        }
    }
}

impl HttpClient {
    pub fn new() -> HttpClient {
        HttpClient::default()
    }

    pub fn add_cookie_header(&self, url: &str, cookie: &str) {
        if let (Ok(url), Ok(cookie)) = (
            Url::parse(url),
            RawCookie::parse(cookie.to_string()),
        ) {
            self.store.insert_cookie(cookie, &url);
        }
    }

    pub fn load_cookies(&self, path: &str) -> Result<(), String> {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("cannot read cookie file {}: {}", path, e))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);
        for line in content.lines() {
            let mut text = line.trim();
            if text.is_empty() {
                continue;
            }
            let mut http_only = false;
            if let Some(rest) = text.strip_prefix("#HttpOnly_") {
                http_only = true;
                text = rest;
            } else if text.starts_with('#') {
                continue;
            }

            // Netscape/curl cookie file:
            // domain, include-subdomains, path, secure, expiry, name, value
            let parts: Vec<&str> = text.splitn(7, '\t').collect();
            if parts.len() < 7 {
                continue;
            }
            let domain = parts[0].trim();
            let include_subdomains = parts[1].eq_ignore_ascii_case("TRUE");
            let path = parts[2].trim();
            let secure = parts[3].eq_ignore_ascii_case("TRUE");
            let expiry = parts[4].trim().parse::<i64>().unwrap_or(0);
            let name = parts[5].trim();
            let value = parts[6];
            if domain.is_empty() || name.is_empty() || (expiry > 0 && expiry <= now) {
                continue;
            }

            let host = domain.trim_start_matches('.');
            let request_path = if path.is_empty() {
                "/"
            } else if path.starts_with('/') {
                path
            } else {
                continue;
            };
            let url = format!(
                "{}://{}{}",
                if secure { "https" } else { "http" },
                host,
                request_path
            );
            let Ok(request_url) = Url::parse(&url) else {
                continue;
            };

            let mut cookie = format!("{}={}", name, value);
            if include_subdomains {
                if domain.starts_with('.') {
                    cookie.push_str(&format!("; Domain={}", domain));
                } else {
                    cookie.push_str(&format!("; Domain=.{}", domain));
                }
            }
            if !path.is_empty() {
                cookie.push_str(&format!("; Path={}", path));
            }
            if secure {
                cookie.push_str("; Secure");
            }
            if http_only {
                cookie.push_str("; HttpOnly");
            }
            if expiry > 0 {
                cookie.push_str(&format!("; Max-Age={}", expiry - now));
            }
            if let Ok(cookie) = RawCookie::parse(cookie) {
                self.store.insert_cookie(cookie, &request_url);
            }
        }
        Ok(())
    }

    pub fn save_cookies(&self, path: &str) -> Result<(), String> {
        let store = self.store.lock();
        let mut out = String::from(
            "# Netscape HTTP Cookie File\n# This file was generated by rxidel.\n\n",
        );
        for cookie in store.iter_unexpired() {
            let (domain, include_subdomains) = match &cookie.domain {
                CookieDomain::HostOnly(domain) => (domain.clone(), false),
                CookieDomain::Suffix(domain) => (
                    if domain.starts_with('.') {
                        domain.clone()
                    } else {
                        format!(".{}", domain)
                    },
                    true,
                ),
                CookieDomain::NotPresent | CookieDomain::Empty => continue,
            };
            let path = &*cookie.path;
            let secure = cookie.secure().unwrap_or(false);
            let http_only = cookie.http_only().unwrap_or(false);
            let expiry = match &cookie.expires {
                CookieExpiration::AtUtc(expiry) => expiry.unix_timestamp(),
                CookieExpiration::SessionEnd => 0,
            };
            out.push_str(&format!(
                "{}{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                if http_only { "#HttpOnly_" } else { "" },
                domain,
                if include_subdomains { "TRUE" } else { "FALSE" },
                path,
                if secure { "TRUE" } else { "FALSE" },
                expiry,
                cookie.name(),
                cookie.value()
            ));
        }
        drop(store);
        fs::write(path, out).map_err(|e| format!("cannot save cookies to {}: {}", path, e))
    }

    fn build_client(&self, opts: &RequestOptions) -> Result<Client, String> {
        let default_connect = 30.0;
        let connect_seconds = opts
            .timeout_seconds
            .map(|seconds| seconds.min(default_connect))
            .unwrap_or(default_connect);
        let mut b: ClientBuilder = Client::builder()
            .cookie_provider(self.store.clone())
            .redirect(reqwest::redirect::Policy::limited(10))
            .connect_timeout(Duration::from_secs_f64(connect_seconds))
            .user_agent(
                opts.user_agent
                    .clone()
                    .unwrap_or_else(|| "Mozilla/5.0 (compatible; rxidel/0.1)".to_string()),
            );
        if let Some(secs) = opts.timeout_seconds {
            b = b.timeout(Duration::from_secs_f64(secs));
        } else {
            b = b.timeout(Duration::from_secs(120));
        }
        if opts.allow_insecure {
            b = b.danger_accept_invalid_certs(true);
        }
        let mut root_certificates = Vec::new();
        if let Some(path) = &opts.ca_certificate {
            if !path.trim().is_empty() {
                root_certificates.extend(certificate_file(path.trim())?);
            }
        }
        if let Some(path) = &opts.ca_directory {
            if !path.trim().is_empty() {
                root_certificates.extend(certificate_directory(path.trim())?);
            }
        }
        for certificate in root_certificates {
            b = b.add_root_certificate(certificate);
        }
        if !opts.follow_redirects {
            // redirects are followed by default; no option exposed to disable
        }
        if let Some(proxy) = &opts.proxy {
            let p = proxy.trim();
            if !p.is_empty() {
                let p = p.strip_prefix("socks=").unwrap_or(p);
                b = b.proxy(reqwest::Proxy::all(p).map_err(|e| format!("invalid proxy `{}`: {}", p, e))?);
            }
        }
        b.build().map_err(|e| format!("cannot build HTTP client: {}", e))
    }

    pub fn fetch(&self, url: &str, opts: &RequestOptions) -> Result<HttpResponse, String> {
        if let Some(wait) = opts.wait_seconds {
            if wait > 0.0 && wait.is_finite() {
                let previous = *self.last_request.lock().unwrap();
                if let Some(previous) = previous {
                    let interval = Duration::from_secs_f64(wait);
                    if let Some(remaining) = interval.checked_sub(previous.elapsed()) {
                        std::thread::sleep(remaining);
                    }
                }
            }
        }
        *self.last_request.lock().unwrap() = Some(std::time::Instant::now());
        let client = self.build_client(opts)?;
        let method_str = opts
            .method
            .clone()
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| {
                if opts.post_data.is_some() || !opts.form.is_empty() {
                    "POST".into()
                } else {
                    "GET".into()
                }
            })
            .to_ascii_uppercase();
        let method = Method::from_bytes(method_str.as_bytes())
            .map_err(|_| format!("invalid HTTP method `{}`", method_str))?;

        let mut retries = 0usize;
        let resp = loop {
            let rb = build_request_builder(&client, url, opts, &method)?;
            match rb.send() {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if status >= 400 {
                        match error_action_for_code(
                            opts.error_handling.as_deref(),
                            &status.to_string(),
                        ) {
                            Some(ErrorAction::Retry) if retries < MAX_RETRIES => {
                                retries += 1;
                                drop(resp);
                                retry_delay(opts);
                                continue;
                            }
                            Some(ErrorAction::Retry) => {
                                return Err(format!(
                                    "HTTP error {} for {} after {} attempts",
                                    status,
                                    url,
                                    retries + 1
                                ));
                            }
                            _ => {}
                        }
                    }
                    break resp;
                }
                Err(error) => {
                    let timed_out = error.is_timeout();
                    let code = if timed_out { "-3" } else { "-1" };
                    if error_action_for_code(opts.error_handling.as_deref(), code)
                        == Some(ErrorAction::Retry)
                        && retries < MAX_RETRIES
                    {
                        retries += 1;
                        retry_delay(opts);
                        continue;
                    }
                    let attempts = retries + 1;
                    let suffix = if retries > 0 {
                        format!(" after {} attempts", attempts)
                    } else {
                        String::new()
                    };
                    let reason = if timed_out {
                        format!("timed out ({})", error)
                    } else {
                        error.to_string()
                    };
                    return Err(format!(
                        "HTTP request to {} failed{}: {}",
                        url, suffix, reason
                    ));
                }
            }
        };

        let status = resp.status().as_u16();
        let final_url = resp.url().to_string();
        let mut header_list = Vec::new();
        let mut content_type = None;
        for (k, v) in resp.headers().iter() {
            let vs = v.to_str().unwrap_or("").to_string();
            if k == reqwest::header::CONTENT_TYPE {
                content_type = Some(vs.clone());
            }
            header_list.push((k.to_string(), vs));
        }
        let limit = crate::dom::MAX_XML_INPUT_BYTES as u64;
        if resp.content_length().is_some_and(|length| length > limit) {
            return Err(format!(
                "resource limit exceeded: response body exceeds {} bytes",
                crate::dom::MAX_XML_INPUT_BYTES
            ));
        }
        let mut bytes = Vec::new();
        resp.take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("failed to read response body from {}: {}", url, e))?;
        if bytes.len() > crate::dom::MAX_XML_INPUT_BYTES {
            return Err(format!(
                "resource limit exceeded: response body exceeds {} bytes",
                crate::dom::MAX_XML_INPUT_BYTES
            ));
        }
        let set_cookies = header_list
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, v)| v.clone())
            .collect();
        Ok(HttpResponse {
            status,
            url: final_url,
            headers: header_list,
            content_type,
            bytes,
            set_cookies,
        })
    }
}

const DEFAULT_MULTIPART_BOUNDARY: &str = "---------------------------1212jhjg2ypsdofx0235p2z5as09";

struct MultipartPart {
    headers: Vec<String>,
    data: Vec<u8>,
}

fn bytes_contain(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|window| window == needle)
}

fn build_multipart_body(fields: &[FormField]) -> Result<(String, Vec<u8>), String> {
    let mut parts = Vec::with_capacity(fields.len());
    for field in fields {
        let disposition = if field.is_file {
            let filename = field.filename.clone().unwrap_or_else(|| field.value.clone());
            format!(
                "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"",
                field.name, filename
            )
        } else if let Some(filename) = &field.filename {
            format!(
                "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"",
                field.name, filename
            )
        } else {
            format!(
                "Content-Disposition: form-data; name=\"{}\"",
                field.name
            )
        };
        let mut headers = vec![disposition];
        if let Some(content_type) = &field.content_type {
            headers.push(format!("Content-Type: {}", content_type));
        }
        let data = if field.is_file {
            fs::read(&field.value)
                .map_err(|e| format!("cannot read form file `{}`: {}", field.value, e))?
        } else {
            field.value.as_bytes().to_vec()
        };
        parts.push(MultipartPart { headers, data });
    }

    // Xidel's first-choice multipart boundary is fixed.  Only append
    // characters when the submitted content would collide with it.
    let mut boundary = DEFAULT_MULTIPART_BOUNDARY.to_string();
    loop {
        let collision = parts.iter().any(|part| {
            part.headers
                .iter()
                .any(|header| header.contains(&boundary))
                || bytes_contain(&part.data, boundary.as_bytes())
        });
        if !collision || boundary.len() >= 70 {
            break;
        }
        boundary.push('x');
    }

    let mut body = Vec::new();
    for part in &parts {
        body.extend_from_slice(b"\r\n--");
        body.extend_from_slice(boundary.as_bytes());
        body.extend_from_slice(b"\r\n");
        for header in &part.headers {
            body.extend_from_slice(header.as_bytes());
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(b"\r\n");
        body.extend_from_slice(&part.data);
    }
    body.extend_from_slice(b"\r\n--");
    body.extend_from_slice(boundary.as_bytes());
    body.extend_from_slice(b"--\r\n");
    Ok((boundary, body))
}

fn build_request_builder(
    client: &Client,
    url: &str,
    opts: &RequestOptions,
    method: &Method,
) -> Result<RequestBuilder, String> {
    let mut rb: RequestBuilder = client.request(method.clone(), url);
    let mut headers = HeaderMap::new();
    let mut has_content_type = false;
    for (name, value) in &opts.headers {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value.trim()),
        ) {
            if hn == reqwest::header::CONTENT_TYPE {
                has_content_type = true;
            }
            headers.insert(hn, hv);
        }
    }
    if !headers.is_empty() {
        rb = rb.headers(headers);
    }
    if !opts.form.is_empty() {
        let (boundary, body) = build_multipart_body(&opts.form)?;
        if !has_content_type {
            rb = rb.header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={}", boundary),
            );
        }
        rb = rb.body(body);
    } else if let Some(data) = &opts.post_data {
        if !has_content_type {
            rb = rb.header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            );
        }
        rb = rb.body(data.clone());
    }
    Ok(rb)
}

/// Decode a response/file body into a string.  Detection order: BOM, explicit
/// charset, XML declaration, HTML meta charset, UTF-8 validity, Windows-1252.
pub fn decode_body(bytes: &[u8], content_type: Option<&str>, force_charset: Option<&str>) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return Encoding::for_label(b"utf-16le")
            .map(|e| e.decode(&bytes[2..]).0.into_owned())
            .unwrap_or_default();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return Encoding::for_label(b"utf-16be")
            .map(|e| e.decode(&bytes[2..]).0.into_owned())
            .unwrap_or_default();
    }
    let mut label: Option<String> = force_charset.map(|s| s.to_string());
    if label.is_none() {
        if let Some(ct) = content_type {
            for part in ct.split(';') {
                let part = part.trim();
                if let Some(v) = part.strip_prefix("charset=").or_else(|| part.strip_prefix("Charset=")) {
                    label = Some(v.trim_matches('"').trim_matches('\'').to_string());
                }
            }
        }
    }
    if label.is_none() {
        let head = &bytes[..bytes.len().min(512)];
        let head_str = String::from_utf8_lossy(head);
        if let Some(pos) = head_str.find("encoding=") {
            let rest = &head_str[pos + 9..];
            let quote = rest.chars().next();
            if quote == Some('"') || quote == Some('\'') {
                if let Some(end) = rest[1..].find(quote.unwrap()) {
                    label = Some(rest[1..1 + end].to_string());
                }
            }
        }
        if label.is_none() {
            let lower = head_str.to_ascii_lowercase();
            if let Some(pos) = lower.find("charset=") {
                let rest = &head_str[pos + 8..];
                let rest_trim = rest.trim_start();
                let end = rest_trim
                    .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '>' || c == '/')
                    .unwrap_or(rest_trim.len());
                if end > 0 {
                    label = Some(rest_trim[..end].to_string());
                }
            }
        }
    }
    if let Some(l) = label {
        if let Some(enc) = Encoding::for_label(l.as_bytes()) {
            let (text, _, _) = enc.decode(bytes);
            return text.into_owned();
        }
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            if let Some(enc) = Encoding::for_label(b"windows-1252") {
                enc.decode(bytes).0.into_owned()
            } else {
                String::from_utf8_lossy(bytes).into_owned()
            }
        }
    }
}
