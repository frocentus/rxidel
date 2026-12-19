//! Runtime state shared by the evaluator, the extraction pipeline and host
//! functions.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::dom::{
    is_known_html_root, parse_html_document, parse_html_fragment, parse_xml_document_with_options,
    sniff_root_tag, InputFormat, NodeRef, XmlParseOptions,
};
use crate::http::{decode_body, error_action_for_code, ErrorAction, HttpClient, RequestOptions};
use crate::value::{
    atomize, json_to_item_owned, json_to_sequence_owned, sequence_to_json, Item, Sequence,
};
use crate::xpath::ast::FunctionDecl;
use crate::xpath::eval::EvalCtx;
use crate::xpath::lexer::find_matching_brace;
use crate::xpath::parser::{parse_expr_source, parse_query};

#[derive(Clone, Debug)]
pub struct RuntimeConfig {
    pub allow_network: bool,
    pub strict_type_checking: bool,
    pub ignore_namespaces: bool,
    pub json_mode: String,
    /// Namespace prefixes declared with the CLI `--xmlns prefix=uri` option.
    pub cli_namespaces: HashMap<String, String>,
    pub default_variable_name: String,
    pub cli_variables: HashMap<String, String>,
    pub external_vars: HashMap<String, Sequence>,
    pub module_paths: Vec<String>,
    pub cli_modules: Vec<(Option<String>, String)>,
    pub stdin_content: Option<String>,
    /// Decoded stdin reserved for the expression-level `read()` builtin.
    /// It is absent when stdin supplied the query or a request option.
    pub stdin_read_content: Option<String>,
    /// Input format used for followed pages when the target does not specify
    /// its own `input-format` property.
    pub input_format: InputFormat,
    pub raw_args: Vec<String>,
    pub debug: bool,
    pub color: String,
    pub stdin_encoding: Option<String>,
    pub no_json: bool,
    pub no_json_literals: bool,
    pub no_json_literals_explicit: Option<bool>,
    pub no_extended_strings: bool,
    pub no_extended_json: bool,
    pub dot_notation: Option<bool>,
    pub print_type_annotations: bool,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        RuntimeConfig {
            allow_network: true,
            strict_type_checking: false,
            ignore_namespaces: false,
            json_mode: "unified".into(),
            cli_namespaces: HashMap::new(),
            default_variable_name: "result".into(),
            cli_variables: HashMap::new(),
            external_vars: HashMap::new(),
            module_paths: Vec::new(),
            cli_modules: Vec::new(),
            stdin_content: None,
            stdin_read_content: None,
            input_format: InputFormat::Auto,
            raw_args: Vec::new(),
            debug: false,
            color: "auto".into(),
            stdin_encoding: None,
            no_json: false,
            no_json_literals: false,
            no_json_literals_explicit: None,
            no_extended_strings: false,
            no_extended_json: false,
            dot_notation: None,
            print_type_annotations: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Page {
    pub raw: String,
    pub bytes: Option<Vec<u8>>,
    pub url: String,
    pub identity: String,
    pub input_format: InputFormat,
    pub doc: Option<NodeRef>,
    pub json: Option<Sequence>,
    pub item: Option<Item>,
    pub content_type: Option<String>,
    pub headers: Vec<(String, String)>,
    pub status: u16,
    pub request: RequestOptions,
    /// Original local input path, when the page came from a file.  This is
    /// used by `--in-place` instead of the canonicalized `url`.
    pub source_path: Option<String>,
    /// True when an HTTP error-handling rule requested `skip`.
    pub skipped: bool,
}

impl Page {
    pub fn context_item(&self) -> Option<Item> {
        self.item.clone().or_else(|| {
            self.json
                .as_ref()
                .and_then(|values| values.first().cloned())
        })
    }

    pub fn context_node(&self) -> Option<NodeRef> {
        self.doc.clone()
    }

    pub fn title_url(&self) -> String {
        self.url.clone()
    }

    pub fn is_document(&self) -> bool {
        self.doc.is_some()
    }
}

pub struct Runtime {
    pub globals: HashMap<String, Sequence>,
    pub assignment_log: Vec<(String, Sequence)>,
    /// Persistent variable log used by x:get-log()/x:clear-log().
    pub log_entries: Vec<(String, Sequence)>,
    pub history: HashMap<String, Vec<Sequence>>,
    pub functions: HashMap<String, FunctionDecl>,
    pub module_functions: HashSet<String>,
    pub http: HttpClient,
    pub config: RuntimeConfig,
    pub eval_depth: usize,
    pub loaded_modules: Vec<String>,
    pub last_error: Option<String>,
    pub request_options: RequestOptions,
    pub base_url: Option<String>,
    /// Static base URI declared by the query prolog (if any).
    pub static_base_uri: Option<String>,
    pub namespace_imports: HashMap<String, String>,
    pub current_template: Option<std::sync::Arc<crate::multipage::Template>>,
    pub current_template_base: Option<String>,
    pub query_base_dir: Option<String>,
    pub stdin_read_buffer: Option<String>,
    /// Ordering maps captured by `<t:siblings-header>` during the current
    /// pattern match and consumed by `<t:siblings>`.
    pub pattern_sibling_orders: HashMap<String, Vec<usize>>,
    /// Bounded cache of compiled XPath regular expressions. Patterns are
    /// commonly reused inside FLWOR loops; compiling them on every call was a
    /// measurable hot-path cost.
    pub regex_cache: HashMap<(String, String), regex::Regex>,
    /// Schema type annotations for validated documents, keyed by document
    /// sequence and element node id. `None` records a schema-typed complex
    /// element (an annotation without a single simple type code).
    pub schema_types: HashMap<(u64, usize), Option<xsd_schema::XmlTypeCode>>,
    /// Language version from the optional `xquery version` declaration.
    pub query_version: Option<String>,
}

impl Runtime {
    pub fn new(config: RuntimeConfig) -> Runtime {
        let stdin_read_buffer = config.stdin_read_content.clone();
        let mut rt = Runtime {
            globals: HashMap::new(),
            assignment_log: Vec::new(),
            log_entries: Vec::new(),
            history: HashMap::new(),
            functions: HashMap::new(),
            module_functions: HashSet::new(),
            http: HttpClient::new(),
            config,
            eval_depth: 0,
            loaded_modules: Vec::new(),
            last_error: None,
            request_options: RequestOptions::default(),
            base_url: None,
            static_base_uri: None,
            namespace_imports: HashMap::new(),
            current_template: None,
            current_template_base: None,
            query_base_dir: None,
            stdin_read_buffer,
            pattern_sibling_orders: HashMap::new(),
            regex_cache: HashMap::new(),
            schema_types: HashMap::new(),
            query_version: None,
        };
        // Command line / environment variables.
        let cli_vars = rt.config.cli_variables.clone();
        for (k, v) in cli_vars {
            rt.globals.insert(k, vec![Item::String(v)]);
        }
        let ext = rt.config.external_vars.clone();
        for (k, v) in ext {
            rt.globals.insert(k, v);
        }
        if let Some(stdin) = rt.config.stdin_content.clone() {
            rt.globals.insert("_stdin".into(), vec![Item::String(stdin)]);
        }
        rt
    }

    pub fn set_global(&mut self, name: &str, value: Sequence) {
        self.globals.insert(name.to_string(), value);
    }

    pub fn get_global(&self, name: &str) -> Option<&Sequence> {
        self.globals.get(name)
    }

    /// Public global assignment (Xidel `name := value`); logs for output.
    pub fn assign_global(&mut self, name: &str, value: Sequence) {
        self.globals.insert(name.to_string(), value.clone());
        self.history.entry(name.to_string()).or_default().push(value.clone());
        self.log_entries.push((name.to_string(), value.clone()));
        self.assignment_log.push((name.to_string(), value));
    }

    pub fn assign_global_silent(&mut self, name: &str, value: Sequence) {
        self.globals.insert(name.to_string(), value.clone());
        self.history.entry(name.to_string()).or_default().push(value);
    }

    pub fn clear_assignments(&mut self) -> Vec<(String, Sequence)> {
        std::mem::take(&mut self.assignment_log)
    }

    pub fn clear_log(&mut self, name: Option<&str>) {
        match name {
            Some(n) => {
                self.history.remove(n);
            }
            None => {
                self.history.clear();
            }
        }
    }

    pub fn module_file_for(&self, prefix: Option<&str>, _uri: &str) -> Option<String> {
        for (p, path) in &self.config.cli_modules {
            if p.as_deref() == prefix {
                return Some(path.clone());
            }
        }
        if let Some((_, path)) = self.config.cli_modules.iter().find(|(p, _)| p.is_none()) {
            return Some(path.clone());
        }
        None
    }

    /// Resolve a file URL or plain path relative to the current base URL.
    pub fn resolve_url(target: &str, base: Option<&str>) -> String {
        let target = target.trim();
        if target.starts_with("http://") || target.starts_with("https://") || target.starts_with("file://") {
            return target.to_string();
        }
        if let Some(base) = base {
            if base.starts_with("http://") || base.starts_with("https://") {
                if let Ok(b) = url::Url::parse(base) {
                    if let Ok(u) = b.join(target) {
                        return u.to_string();
                    }
                }
            }
            if base.starts_with("file://") {
                if let Ok(b) = url::Url::parse(base) {
                    if let Ok(u) = b.join(target) {
                        return u.to_string();
                    }
                }
            }
            let base_path = Path::new(base);
            if let Some(parent) = base_path.parent() {
                let joined = parent.join(target);
                return joined.to_string_lossy().to_string();
            }
        }
        target.to_string()
    }

    pub fn read_file_source(&mut self, path: &str, format: InputFormat, input_encoding: Option<&str>) -> Result<Page, String> {
        if fs::metadata(path)
            .map(|metadata| metadata.len() > crate::dom::MAX_XML_INPUT_BYTES as u64)
            .unwrap_or(false)
        {
            return Err(format!(
                "resource limit exceeded: `{}` exceeds {} bytes",
                path,
                crate::dom::MAX_XML_INPUT_BYTES
            ));
        }
        let bytes = fs::read(path).map_err(|e| format!("cannot read `{}`: {}", path, e))?;
        let content = decode_body(&bytes, None, input_encoding);
        let url = fs::canonicalize(path)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| path.to_string());
        let identity = url.clone();
        let mut page = self.parse_page_content(
            content,
            Some(bytes),
            Some(url),
            Some(identity),
            None,
            format,
            Some(path),
        )?;
        page.headers.clear();
        page.status = 0;
        page.source_path = Some(path.to_string());
        Ok(page)
    }

    pub fn fetch_http_page(&mut self, url: &str, opts: &RequestOptions) -> Result<Page, String> {
        if !self.config.allow_network {
            return Err(format!("network access is disabled; cannot fetch {}", url));
        }
        let request_identity = format!("{}\0{}", url, opts.request_key());
        let resp = self.http.fetch(url, opts)?;
        if resp.status >= 400 {
            match error_action_for_code(opts.error_handling.as_deref(), &resp.status.to_string()) {
                Some(ErrorAction::Skip) => {
                    return Ok(Page {
                        raw: String::new(),
                        bytes: None,
                        url: resp.url.clone(),
                        identity: request_identity.clone(),
                        input_format: InputFormat::Text,
                        doc: None,
                        json: None,
                        item: None,
                        content_type: resp.content_type,
                        headers: resp.headers,
                        status: resp.status,
                        request: opts.clone(),
                        source_path: None,
                        skipped: true,
                    });
                }
                Some(ErrorAction::Accept) | Some(ErrorAction::Ignore) => {}
                Some(ErrorAction::Retry) => {
                    return Err(format!(
                        "HTTP error {} for {} after retry limit",
                        resp.status, resp.url
                    ));
                }
                Some(ErrorAction::Abort) | None => {
                    return Err(format!("HTTP error {} for {}", resp.status, resp.url));
                }
            }
        }
        let bytes = resp.bytes;
        let content = decode_body(&bytes, resp.content_type.as_deref(), None);
        let mut page = self.parse_page_content(
            content,
            Some(bytes),
            Some(resp.url.clone()),
            Some(request_identity),
            resp.content_type.clone(),
            InputFormat::Auto,
            Some(url),
        )?;
        page.headers = resp.headers.clone();
        page.status = resp.status;
        page.request = opts.clone();
        Ok(page)
    }

    /// Load a URL that may be HTTP(S), a file:// URL, or a local path.
    pub fn load_url(&mut self, target: &str, opts: &RequestOptions) -> Result<Page, String> {
        if target.starts_with("http://") || target.starts_with("https://") {
            return self.fetch_http_page(target, opts);
        }
        if let Some(path) = target.strip_prefix("file://") {
            let decoded = percent_decode(path);
            return self.read_file_source(&decoded, InputFormat::Auto, None);
        }
        self.read_file_source(target, InputFormat::Auto, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn parse_page_content(
        &mut self,
        content: String,
        bytes: Option<Vec<u8>>,
        url: Option<String>,
        identity: Option<String>,
        content_type: Option<String>,
        format: InputFormat,
        path_hint: Option<&str>,
    ) -> Result<Page, String> {
        let requested_format = format;
        if content.len() > crate::dom::MAX_XML_INPUT_BYTES {
            return Err(format!(
                "resource limit exceeded: input exceeds {} bytes",
                crate::dom::MAX_XML_INPUT_BYTES
            ));
        }
        let mut actual = format;
        if actual == InputFormat::Auto {
            let t = content.trim_start();
            let ext = path_hint
                .or(url.as_deref())
                .and_then(|p| Path::new(p).extension().and_then(|e| e.to_str()))
                .map(|s| s.to_ascii_lowercase());
            let ct_json = content_type
                .as_deref()
                .map(|s| s.to_ascii_lowercase().contains("json"))
                .unwrap_or(false);
            if ct_json
                || ((t.starts_with('{') || t.starts_with('['))
                    && (ext.as_deref() == Some("json")
                        || serde_json::from_str::<serde_json::Value>(t).is_ok()))
            {
                actual = InputFormat::Json;
            } else if t.starts_with('<') {
                if t.to_ascii_lowercase().starts_with("<!doctype html")
                    || t.to_ascii_lowercase().starts_with("<html")
                {
                    actual = InputFormat::Html;
                } else if let Some(root) = sniff_root_tag(&content) {
                    if is_known_html_root(&root) {
                        actual = InputFormat::Html;
                    } else {
                        actual = InputFormat::Xml;
                    }
                } else {
                    actual = InputFormat::Xml;
                }
            } else {
                actual = InputFormat::Text;
            }
        }
        let url_opt = url.clone();
        let identity = identity.unwrap_or_else(|| {
            url.clone().unwrap_or_else(|| format!("inline:{}", stable_hash(&content)))
        });
        match actual {
            InputFormat::Json | InputFormat::JsonStrict => {
                let trimmed = content.trim();
                let parsed: serde_json::Value = match serde_json::from_str(trimmed) {
                    Ok(v) => v,
                    Err(e) => {
                        if actual == InputFormat::Json {
                            // Liberal fallback: strip trailing commas, NaN and
                            // comments is deliberately conservative.
                            let cleaned = strip_json_comments(trimmed);
                            serde_json::from_str(&cleaned)
                                .map_err(|_| format!("invalid JSON input: {}", e))?
                        } else {
                            return Err(format!("invalid JSON input: {}", e));
                        }
                    }
                };
                let legacy_null = matches!(
                    self.config.json_mode.to_ascii_lowercase().as_str(),
                    "jsoniq" | "deprecated"
                );
                let seq = if legacy_null {
                    vec![json_to_item_owned(parsed)]
                } else {
                    json_to_sequence_owned(parsed)
                };
                Ok(Page {
                    raw: content,
                    bytes,
                    url: url.unwrap_or_default(),
                    identity,
                    input_format: actual,
                    doc: None,
                    json: Some(seq),
                    item: None,
                    content_type,
                    headers: Vec::new(),
                    status: 0,
                    request: RequestOptions::default(),
                    source_path: None,
                    skipped: false,
                })
            }
            InputFormat::Text => {
                let item = Item::String(content.clone());
                Ok(Page {
                    raw: content,
                    bytes,
                    url: url.unwrap_or_default(),
                    identity,
                    input_format: actual,
                    doc: None,
                    json: None,
                    item: Some(item),
                    content_type,
                    headers: Vec::new(),
                    status: 0,
                    request: RequestOptions::default(),
                    source_path: None,
                    skipped: false,
                })
            }
            InputFormat::Html => {
                let mut doc = parse_html_document(&content, url_opt, InputFormat::Html);
                if self.config.ignore_namespaces {
                    doc = crate::dom::strip_namespaces(doc);
                }
                let node = NodeRef::document(doc);
                Ok(Page {
                    raw: content,
                    bytes,
                    url: url.unwrap_or_default(),
                    identity,
                    input_format: InputFormat::Html,
                    doc: Some(node.clone()),
                    json: None,
                    item: Some(Item::Node(node)),
                    content_type,
                    headers: Vec::new(),
                    status: 0,
                    request: RequestOptions::default(),
                    source_path: None,
                    skipped: false,
                })
            }
            InputFormat::Xml | InputFormat::XmlStrict | InputFormat::Auto => {
                // Upstream's `xml`/`auto` parser is HTML-based and does not
                // expand DTD entities.  The `dtd-broken` compatibility fixture
                // also exposes its top-level whitespace behavior.  Keep the
                // tolerant quick-xml path, but disable DTD expansion and
                // preserve document-level whitespace for auto-parsed DTDs.
                let auto_with_dtd = requested_format == InputFormat::Auto
                    && content.to_ascii_lowercase().contains("<!doctype");
                // HTTP XML responses preserve the whitespace text nodes around
                // the document element (upstream's HTML-based XML parser does
                // this for fetched pages); local auto-detected XML files keep
                // the historical root-whitespace stripping.
                let http_xml = content_type
                    .as_deref()
                    .map(|ct| ct.to_ascii_lowercase().contains("xml"))
                    .unwrap_or(false);
                let xml_options = XmlParseOptions {
                    expand_dtd: !auto_with_dtd,
                    preserve_root_whitespace: actual != InputFormat::XmlStrict
                        && (auto_with_dtd || http_xml),
                    normalize_pi: actual == InputFormat::XmlStrict,
                };
                let doc = match parse_xml_document_with_options(
                    &content,
                    url_opt,
                    InputFormat::Xml,
                    xml_options,
                ) {
                    Ok(d) => d,
                    Err(e) => {
                        if actual == InputFormat::XmlStrict || e.is_security_error() {
                            return Err(format!("invalid XML input: {}", e));
                        }
                        parse_html_fragment(&content, url.clone(), InputFormat::Xml)
                    }
                };
                let mut doc = doc;
                if self.config.ignore_namespaces {
                    doc = crate::dom::strip_namespaces(doc);
                }
                let node = NodeRef::document(doc);
                Ok(Page {
                    raw: content,
                    bytes,
                    url: url.unwrap_or_default(),
                    identity,
                    input_format: InputFormat::Xml,
                    doc: Some(node.clone()),
                    json: None,
                    item: Some(Item::Node(node)),
                    content_type,
                    headers: Vec::new(),
                    status: 0,
                    request: RequestOptions::default(),
                    source_path: None,
                    skipped: false,
                })
            }
        }
    }

    pub fn set_page_globals(&mut self, page: &Page) {
        self.set_global("raw", vec![Item::String(page.raw.clone())]);
        self.set_global("url", vec![Item::String(page.url.clone())]);
        let (host, path) = match url::Url::parse(&page.url) {
            Ok(u) => (
                u.host_str().unwrap_or("").to_string(),
                u.path().to_string(),
            ),
            Err(_) => {
                let p = Path::new(&page.url);
                (String::new(), p.to_string_lossy().to_string())
            }
        };
        self.set_global("host", vec![Item::String(host)]);
        self.set_global("path", vec![Item::String(path)]);
        if let Some(json) = &page.json {
            self.set_global("json", json.clone());
        } else {
            self.globals.remove("json");
        }
        let headers: Sequence = page
            .headers
            .iter()
            .map(|(k, v)| Item::String(format!("{}: {}", k, v)))
            .collect();
        self.set_global("headers", headers);
        self.base_url = Some(page.url.clone());
    }

    pub fn load_doc_builtin(&mut self, url: &str) -> Result<NodeRef, String> {
        let resolved = Runtime::resolve_url(url, self.base_url.as_deref());
        if resolved.starts_with("http://") || resolved.starts_with("https://") || resolved.starts_with("file://") {
            let opts = self.request_options.clone();
            let page = self.load_url(&resolved, &opts)?;
            return page
                .doc
                .ok_or_else(|| format!("`{}` is not an XML/HTML document", resolved));
        }
        let page = self.read_file_source(&resolved, InputFormat::Auto, None)?;
        page.doc
            .ok_or_else(|| format!("`{}` is not an XML/HTML document", resolved))
    }

    /// Replace `{expression}` segments in an extended string.  This is the
    /// substitution Xidel applies to request URLs, methods, headers and POST
    /// data when a request is prepared.
    pub fn expand_extended_string(&mut self, raw: &str, ctx: &EvalCtx) -> Result<String, String> {
        if !raw.contains('{') && !raw.contains('}') {
            return Ok(raw.to_string());
        }
        let mut out = String::with_capacity(raw.len());
        let bytes = raw.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let ch = raw[i..].chars().next().unwrap();
            if ch == '{' {
                if bytes.get(i + 1) == Some(&b'{') {
                    out.push('{');
                    i += 2;
                    continue;
                }
                let end = find_matching_brace(raw, i)?;
                let inner = &raw[i + 1..end];
                let expr = parse_expr_source(inner.trim()).map_err(|e| {
                    format!("extended string expression `{}` parse error: {}", inner.trim(), e)
                })?;
                let seq = self.eval_expr(&expr, ctx).map_err(|e| {
                    format!("extended string expression `{}` failed: {}", inner.trim(), e)
                })?;
                let atoms = atomize(&seq).unwrap_or_default();
                out.push_str(
                    &atoms
                        .iter()
                        .map(|item| item.string_value())
                        .collect::<Vec<_>>()
                        .join(" "),
                );
                i = end + 1;
            } else if ch == '}' {
                if bytes.get(i + 1) == Some(&b'}') {
                    out.push('}');
                    i += 2;
                } else {
                    out.push('}');
                    i += 1;
                }
            } else {
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        Ok(out)
    }

    /// Evaluate a standalone query against no particular focus and return the
    /// resulting sequence.  Context item defaults to the empty sequence.
    pub fn eval_source(&mut self, src: &str, ctx: &mut crate::xpath::eval::EvalCtx) -> Result<Sequence, String> {
        let expr = parse_query(src).map_err(|e| format!("parse error: {}", e))?;
        self.eval_expr_public(&expr, ctx)
    }

    /// Convert the runtime's current globals into a JSON object (for debugging).
    pub fn globals_json(&self) -> String {
        let props: Vec<(String, Sequence)> = self
            .globals
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let item = Item::Object(props);
        serde_json::to_string_pretty(&sequence_to_json(&vec![item])).unwrap_or_default()
    }
}

fn stable_hash(s: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn strip_json_comments(s: &str) -> String {
    // Remove // and /* */ comments outside strings and trailing commas.
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    let mut in_str = false;
    let mut quote = b'"';
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if b == quote {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_str = true;
            quote = b;
            out.push(b as char);
            i += 1;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
        } else {
            out.push(b as char);
            i += 1;
        }
    }
    // Remove trailing commas before } or ] outside strings.
    let mut result = String::with_capacity(out.len());
    let chars: Vec<char> = out.chars().collect();
    let mut j = 0usize;
    let mut in_s = false;
    let mut q = '"';
    while j < chars.len() {
        let c = chars[j];
        if in_s {
            result.push(c);
            if c == '\\' && j + 1 < chars.len() {
                result.push(chars[j + 1]);
                j += 2;
                continue;
            }
            if c == q {
                in_s = false;
            }
            j += 1;
            continue;
        }
        if c == '"' || c == '\'' {
            in_s = true;
            q = c;
            result.push(c);
            j += 1;
            continue;
        }
        if c == ',' {
            let mut k = j + 1;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            if k < chars.len() && (chars[k] == '}' || chars[k] == ']') {
                j += 1;
                continue;
            }
        }
        result.push(c);
        j += 1;
    }
    result
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Load a module file into the runtime, registering its namespace prefix,
/// variables and functions.  Returns declared functions/variables through the
/// runtime itself.
fn parse_module_header(content: &str) -> (Option<(String, String)>, &str) {
    let trimmed = content.trim_start_matches('\u{feff}');
    let t = trimmed.trim_start();
    let Some(rest) = t.strip_prefix("module") else {
        return (None, t);
    };
    let rest_ws = rest.trim_start();
    if rest_ws.len() == rest.len() {
        return (None, t);
    }
    let Some(rest) = rest_ws.strip_prefix("namespace") else {
        return (None, t);
    };
    let rest_ws = rest.trim_start();
    if rest_ws.len() == rest.len() {
        return (None, t);
    }
    // prefix
    let mut prefix_end = 0usize;
    for (i, c) in rest_ws.char_indices() {
        if c.is_whitespace() || c == '=' {
            prefix_end = i;
            break;
        }
        prefix_end = i + c.len_utf8();
    }
    if prefix_end == 0 {
        return (None, t);
    }
    let prefix = rest_ws[..prefix_end].to_string();
    let after_prefix = rest_ws[prefix_end..].trim_start();
    let Some(after_eq) = after_prefix.strip_prefix('=') else {
        return (None, t);
    };
    let after_eq = after_eq.trim_start();
    let Some(quote) = after_eq.chars().next() else {
        return (None, t);
    };
    if quote != '"' && quote != '\'' {
        return (None, t);
    }
    let Some(end_quote) = after_eq[1..].find(quote) else {
        return (None, t);
    };
    let uri = after_eq[1..1 + end_quote].to_string();
    let after_uri = after_eq[1 + end_quote + 1..].trim_start();
    let Some(after_semi) = after_uri.strip_prefix(';') else {
        return (None, t);
    };
    (Some((prefix, uri)), after_semi)
}

pub fn resolve_module_path(rt: &Runtime, path: &str, base_dir: Option<&Path>) -> Option<String> {
    let p = Path::new(path);
    if p.is_absolute() && p.exists() {
        return Some(path.to_string());
    }
    if p.exists() {
        return Some(fs::canonicalize(p).map(|c| c.to_string_lossy().to_string()).unwrap_or_else(|_| path.to_string()));
    }
    if let Some(dir) = base_dir {
        let candidate = dir.join(path);
        if candidate.exists() {
            return Some(
                fs::canonicalize(&candidate)
                    .map(|c| c.to_string_lossy().to_string())
                    .unwrap_or_else(|_| candidate.to_string_lossy().to_string()),
            );
        }
    }
    for mp in &rt.config.module_paths {
        let candidate = Path::new(mp).join(path);
        if candidate.exists() {
            return Some(
                fs::canonicalize(&candidate)
                    .map(|c| c.to_string_lossy().to_string())
                    .unwrap_or_else(|_| candidate.to_string_lossy().to_string()),
            );
        }
    }
    None
}

fn alias_module_name(name: &str, declared: Option<&str>, alias: Option<&str>) -> String {
    if let (Some(d), Some(a)) = (declared, alias) {
        if d != a {
            if let Some(local) = name.strip_prefix(&format!("{}:", d)) {
                return format!("{}:{}", a, local);
            }
        }
    }
    name.to_string()
}

/// Load an XQuery module file and register its exported functions and
/// variables in the runtime.  `alias` maps the module's declared namespace
/// prefix to another prefix (CLI `--module alias=file` or an importing
/// module).  The declared prefix is always registered as well, so functions in
/// the module body keep working.
pub fn load_module_file(rt: &mut Runtime, path: &str, alias: Option<&str>) -> Result<(), String> {
    load_module_file_inner(rt, path, alias, None, 0)
}

fn load_module_file_inner(
    rt: &mut Runtime,
    path: &str,
    alias: Option<&str>,
    base_dir: Option<&Path>,
    depth: usize,
) -> Result<(), String> {
    if depth > 32 {
        return Err("module import nesting is too deep".into());
    }
    let resolved = resolve_module_path(rt, path, base_dir)
        .ok_or_else(|| format!("cannot find module file `{}`", path))?;
    let content = fs::read_to_string(&resolved)
        .map_err(|e| format!("cannot read module `{}`: {}", resolved, e))?;
    let (header, rest) = parse_module_header(&content);
    let declared_prefix = header.as_ref().map(|(p, _)| p.clone());
    if let Some((prefix, uri)) = &header {
        rt.namespace_imports.insert(uri.clone(), prefix.clone());
    }
    let expr = parse_query(rest).map_err(|e| format!("cannot parse module `{}`: {}", resolved, e))?;
    let prolog = match expr {
        crate::xpath::ast::Expr::Prolog { prolog, .. } => prolog,
        _ => crate::xpath::ast::Prolog::default(),
    };
    let module_dir = Path::new(&resolved).parent().map(|p| p.to_path_buf());
    // Imports first: later declarations/variables may refer to them.
    for imp in &prolog.imports {
        let mut loaded = false;
        for loc in &imp.locations {
            if let Some(p) = resolve_module_path(rt, loc, module_dir.as_deref()) {
                load_module_file_inner(
                    rt,
                    &p,
                    imp.prefix.as_deref(),
                    Path::new(&p).parent(),
                    depth + 1,
                )?;
                loaded = true;
                break;
            }
        }
        if !loaded && !imp.locations.is_empty() {
            return Err(format!(
                "cannot locate imported module `{}` for `{}`",
                imp.uri, resolved
            ));
        }
        // With no `at` locations, assume the module was preloaded via --module
        // or resolved by its namespace URI.
    }
    for (p, uri) in &prolog.namespaces {
        rt.namespace_imports.insert(uri.clone(), p.clone());
    }
    let effective_alias = alias.map(|s| s.to_string()).or_else(|| declared_prefix.clone());
    for f in &prolog.functions {
        let mut original = f.clone();
        let alias_name = alias_module_name(&original.name, declared_prefix.as_deref(), effective_alias.as_deref());
        rt.functions.insert(original.name.clone(), original.clone());
        rt.module_functions.insert(original.name.clone());
        if alias_name != original.name {
            original.name = alias_name.clone();
            rt.functions.insert(alias_name.clone(), original);
            rt.module_functions.insert(alias_name);
        }
    }
    for v in &prolog.variables {
        let value = if v.external {
            if let Some(existing) = rt.globals.get(&v.name).cloned() {
                existing
            } else if let Ok(env) = std::env::var(&v.name) {
                vec![Item::String(env)]
            } else if let Some(e) = &v.expr {
                let mut ctx = crate::xpath::eval::EvalCtx::new(None);
                rt.eval_expr_public(e, &mut ctx).map_err(|err| format!("module variable ${}: {}", v.name, err))?
            } else {
                Vec::new()
            }
        } else if let Some(e) = &v.expr {
            let mut ctx = crate::xpath::eval::EvalCtx::new(None);
            rt.eval_expr_public(e, &mut ctx)
                .map_err(|err| format!("module variable ${}: {}", v.name, err))?
        } else {
            Vec::new()
        };
        let alias_name = alias_module_name(&v.name, declared_prefix.as_deref(), effective_alias.as_deref());
        rt.globals.insert(v.name.clone(), value.clone());
        if alias_name != v.name {
            rt.globals.insert(alias_name, value);
        }
    }
    Ok(())
}
