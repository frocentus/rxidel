//! Command-line parsing for rxidel.  We implement a custom parser because
//! Xidel's argument order, grouping brackets and sticky options are part of its
//! interface.

use std::io::{IsTerminal, Read};

use crate::dom::InputFormat;
use crate::http::decode_body;
use crate::engine::EngineOptions;
use crate::http::{FormField, RequestOptions};
use crate::output::{NodeFormat, OutputFormat, OutputOptions};
use crate::program::{
    build_program, ExtractKind, ExtractSpec, FollowSpec, InputSpec, Program, WorkItem,
};
use crate::runtime::RuntimeConfig;

pub struct Cli {
    pub program: Program,
    pub output: OutputOptions,
    pub runtime_config: RuntimeConfig,
    pub engine_options: EngineOptions,
    pub load_cookies: Vec<String>,
    pub save_cookies: Option<String>,
    pub in_place: bool,
    pub http_defaults: RequestOptions,
}

#[allow(clippy::large_enum_variant)]
pub enum CliOutcome {
    Run(Cli),
    Version(String),
    Help(String),
}

pub const VERSION_TEXT: &str = "rxidel 0.1.0 (Rust rewrite of Xidel)";

pub fn version_text() -> String {
    VERSION_TEXT.to_string()
}

pub fn help_text() -> String {
    r#"rxidel - download and extract data from HTML/XML pages or JSON APIs

USAGE:
    rxidel [OPTIONS] <input>... [EXTRACTION OPTIONS]

INPUTS:
    URL, file name, "-" for stdin, or literal HTML/XML/JSON data.
    The input format is auto-detected unless --input-format is given.

EXTRACTION:
    -e, --extract EXPR        Extract a value. EXPR is XPath/XQuery, CSS,
                              a pattern/template (when it starts with "<"),
                              or a multipage template.
    -f, --follow EXPR         Follow links/requests selected by EXPR.
        --follow-level N      Maximum follow depth (default: unlimited).
        --allow-repetitions   Allow visiting the same page more than once.
        --xpath EXPR          Evaluate EXPR as XPath/XQuery.
        --xquery EXPR         Evaluate EXPR as XQuery.
        --css SELECTOR        Evaluate EXPR as a CSS selector.
        --extract-kind KIND   auto, xpath, xquery, css, pattern, multipage.
        --extract-file FILE   Read the extract expression from FILE.
        --template-file FILE  Read a multipage template from FILE.
        --extract-exclude LIST / --extract-include LIST
        --hide-variable-names
        --default-variable-name NAME
        --follow-kind KIND, --follow-exclude LIST, --follow-include LIST

HTTP:
    -d, --post DATA           POST URL-encoded data.
    -F, --form FIELD          multipart/form-data field (name=value or name=@file).
    -X, --method METHOD       HTTP method (default GET/POST).
    -H, --header "K: V"       Additional request header.
        --user-agent UA       User-Agent header.
        --proxy URL           Use an HTTP proxy.
        --wait SECONDS        Delay between retries (and followed requests).
        --timeout SECONDS     Total request timeout in seconds.
        --no-check-certificate
        --ca-certificate FILE Trust the certificates in FILE (PEM/DER).
        --ca-directory DIR    Trust certificate files found in DIR.
        --compressed          Request compressed responses.
        --load-cookies FILE / --save-cookies FILE
        --print-received-headers
        --error-handling RULES  e.g. 5xx=retry,404=accept,5xx=skip

OUTPUT:
        --output-format FMT   adhoc (default), xml, html, xml-wrapped,
                              json-wrapped, bash, cmd.
        --output-node-format FMT  text (default), xml, html.
        --output-separator S  Separator between output items (default newline).
        --output-header S / --output-footer S / --output-declaration S
        --output-node-indent[=N]   Pretty-print XML/HTML (N spaces, default 2)
        --in-place             Replace local input files with the output
        --printed-json-format compact|pretty
        --print-type-annotations
        --silent, -s          Do not print status/warning messages.
    -q, --quiet               Same as --silent.
        --verbose
        --xml                 Same as --input-format=xml --output-format=xml.
        --html                Same as --input-format=html --output-format=html.

QUERY OPTIONS:
        --input-format FMT    auto, html, xml, xml-strict, json, json-strict, text.
        --variable NAME[=VALUE]   Declare a variable (from environment if no value).
        --module [PREFIX=]FILE    Import an XQuery module.
        --module-path DIR         Add a module search path.
        --ignore-namespaces   Ignore namespaces when matching names.
        --strict-type-checking
        --json-mode MODE      standard, jsoniq, unified, deprecated.
        --color MODE          auto, never, always, json, xml.

    [ ... ]                   Group options; followed pages inside a group do not
                              affect the pipeline outside it.

    --version, --help, --usage, -h

Basic examples:
    rxidel http://example.org --extract //title
    rxidel page.html -f //a -e //title
    rxidel data.json -e '($json).items'
    rxidel page.html --css 'div.content > p'
    rxidel page.html -e '<a class="item">{.}</a>+'
"#
    .to_string()
}

fn split_options_line(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match c {
            '"' | '\'' => {
                if quote == Some(c) {
                    quote = None;
                } else if quote.is_none() {
                    quote = Some(c);
                } else {
                    cur.push(c);
                }
            }
            '\\' => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            c if c.is_whitespace() && quote.is_none() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[derive(Clone)]
struct BracketScope {
    http: RequestOptions,
    post_consumed: bool,
    form_consumed: bool,
}

struct ParserState {
    lists: Vec<Vec<WorkItem>>,
    bracket_scopes: Vec<BracketScope>,
    output: OutputOptions,
    extract_kind: ExtractKind,
    extract_exclude: Vec<String>,
    extract_include: Vec<String>,
    template_action: Option<String>,
    follow_kind: ExtractKind,
    follow_exclude: Vec<String>,
    follow_include: Vec<String>,
    follow_level: usize,
    input_format: InputFormat,
    http: RequestOptions,
    post_consumed: bool,
    form_consumed: bool,
    allow_repetitions: bool,
    silent: bool,
    verbose: bool,
    print_headers: bool,
    runtime_config: RuntimeConfig,
    load_cookies: Vec<String>,
    save_cookies: Option<String>,
    stdin_content: Option<String>,
    stdin_used_for_expr: bool,
    stdin_used_for_request: bool,
    in_place: bool,
}

impl ParserState {
    fn new(raw_args: Vec<String>) -> ParserState {
        ParserState {
            lists: vec![Vec::new()],
            bracket_scopes: Vec::new(),
            output: OutputOptions::default(),
            extract_kind: ExtractKind::Auto,
            extract_exclude: vec!["_follow".into()],
            extract_include: Vec::new(),
            template_action: None,
            follow_kind: ExtractKind::Auto,
            follow_exclude: Vec::new(),
            follow_include: Vec::new(),
            follow_level: 99999,
            input_format: InputFormat::Auto,
            http: RequestOptions::default(),
            post_consumed: false,
            form_consumed: false,
            allow_repetitions: false,
            silent: false,
            verbose: false,
            print_headers: false,
            runtime_config: RuntimeConfig {
                raw_args,
                ..RuntimeConfig::default()
            },
            load_cookies: Vec::new(),
            save_cookies: None,
            stdin_content: None,
            stdin_used_for_expr: false,
            stdin_used_for_request: false,
            in_place: false,
        }
    }

    fn expression_value(&mut self, v: String) -> String {
        if v == "-" {
            self.stdin_used_for_expr = true;
            self.stdin_content.clone().unwrap_or_default()
        } else {
            v
        }
    }

    fn items_mut(&mut self) -> &mut Vec<WorkItem> {
        self.lists.last_mut().unwrap()
    }

    fn add_input(&mut self, source: String) {
        let spec = InputSpec {
            source,
            http: self.http.clone(),
            format: self.input_format,
            encoding: None,
        };
        self.items_mut().push(WorkItem::Input(spec));
        if self.http.post_data.is_some() {
            self.post_consumed = true;
        }
        if !self.http.form.is_empty() {
            self.form_consumed = true;
        }
    }

    fn add_extract(&mut self, expr: String, kind: ExtractKind) {
        self.add_extract_with_base(expr, kind, None);
    }

    fn add_extract_with_base(&mut self, expr: String, kind: ExtractKind, base_dir: Option<String>) {
        let spec = ExtractSpec {
            expr,
            kind,
            exclude: self.extract_exclude.clone(),
            include: self.extract_include.clone(),
            template_action: self.template_action.clone(),
            base_dir,
        };
        self.items_mut().push(WorkItem::Extract(spec));
    }

    fn add_follow(&mut self, expr: String, kind: ExtractKind) {
        let spec = FollowSpec {
            expr,
            kind,
            exclude: self.follow_exclude.clone(),
            include: self.follow_include.clone(),
            level: self.follow_level,
            download: None,
            request: self.http.clone(),
        };
        self.items_mut().push(WorkItem::Follow(spec));
    }

    fn last_extract_mut(&mut self) -> Option<&mut ExtractSpec> {
        for item in self.lists.last_mut()?.iter_mut().rev() {
            if let WorkItem::Extract(s) = item {
                return Some(s);
            }
        }
        None
    }

    fn last_follow_mut(&mut self) -> Option<&mut FollowSpec> {
        for item in self.lists.last_mut()?.iter_mut().rev() {
            if let WorkItem::Follow(s) = item {
                return Some(s);
            }
        }
        None
    }

    fn last_input_mut(&mut self) -> Option<&mut InputSpec> {
        for item in self.lists.last_mut()?.iter_mut().rev() {
            if let WorkItem::Input(s) = item {
                return Some(s);
            }
        }
        None
    }

}

fn split_long(arg: &str) -> (String, Option<String>) {
    let body = &arg[2..];
    match body.split_once('=') {
        Some((n, v)) => (n.to_string(), Some(v.to_string())),
        None => (body.to_string(), None),
    }
}

fn long_takes_value(name: &str) -> bool {
    matches!(
        name,
        "input" | "data" | "download" | "extract" | "extract-exclude" | "extract-include"
            | "extract-file" | "extract-kind" | "css" | "xpath" | "xpath2" | "xpath3"
            | "xpath3.0" | "xpath3.1" | "xquery" | "xquery1" | "xquery3" | "xquery3.0"
            | "xquery3.1" | "template-file" | "template-action" | "module" | "module-path"
            | "follow" | "follow-kind" | "follow-exclude" | "follow-include" | "follow-file"
            | "follow-level" | "wait" | "user-agent" | "proxy" | "post" | "form" | "method"
            | "header" | "load-cookies" | "save-cookies" | "error-handling" | "ca-certificate"
            | "ca-directory" | "timeout" | "default-variable-name" | "print-variables" | "variable"
            | "xmlns" | "output-node-format" | "printed-node-format" | "output-json-indent"
            | "printed-json-format" | "output-format" | "output-encoding" | "output-declaration"
            | "output-separator" | "output-header" | "output-footer" | "output-key-order"
            | "color" | "stdin-encoding" | "input-format" | "json-mode" | "dot-notation"
    )
}

fn short_takes_value(ch: char) -> bool {
    matches!(ch, 'e' | 'f' | 'd' | 'F' | 'H' | 'X' | 'A')
}

struct ScanToken {
    long: Option<String>,
    short: Option<char>,
    is_positional: bool,
}

/// Iterate over argument tokens, skipping values of options.
fn scan_tokens(args: &[String], start: usize) -> Vec<ScanToken> {
    let mut out = Vec::new();
    let mut i = start;
    let mut after_dd = false;
    while i < args.len() {
        let a = &args[i];
        if after_dd {
            out.push(ScanToken {
                long: None,
                short: None,
                is_positional: true,
            });
            i += 1;
            continue;
        }
        if a == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if a == "[" || a == "]" {
            i += 1;
            continue;
        }
        if let Some(body) = a.strip_prefix("--") {
            let (name, inline) = match body.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v)),
                None => (body.to_string(), None),
            };
            let takes = long_takes_value(&name);
            out.push(ScanToken {
                long: Some(name),
                short: None,
                is_positional: false,
            });
            if takes && inline.is_none() {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if a.starts_with('-') && a.len() > 1 && a != "-" {
            let chars: Vec<char> = a[1..].chars().collect();
            let ch = chars[0];
            out.push(ScanToken {
                long: None,
                short: Some(ch),
                is_positional: false,
            });
            if short_takes_value(ch) && chars.len() == 1 {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        out.push(ScanToken {
            long: None,
            short: None,
            is_positional: true,
        });
        i += 1;
    }
    out
}

fn future_has_positional(args: &[String], idx: usize) -> bool {
    scan_tokens(args, idx + 1).iter().any(|t| t.is_positional)
}

fn future_has_extract(args: &[String], idx: usize) -> bool {
    scan_tokens(args, idx + 1).iter().any(|t| {
        matches!(
            t.long.as_deref(),
            Some("extract")
                | Some("extract-file")
                | Some("xpath")
                | Some("xpath2")
                | Some("xpath3")
                | Some("xpath3.0")
                | Some("xpath3.1")
                | Some("xquery")
                | Some("xquery1")
                | Some("xquery3")
                | Some("xquery3.0")
                | Some("xquery3.1")
                | Some("css")
                | Some("template-file")
        ) || t.short == Some('e')
    })
}

fn future_has_follow(args: &[String], idx: usize) -> bool {
    scan_tokens(args, idx + 1).iter().any(|t| {
        matches!(
            t.long.as_deref(),
            Some("follow") | Some("follow-file")
        ) || t.short == Some('f')
    })
}

fn items_have_stdin_input(items: &[WorkItem]) -> bool {
    items.iter().any(|i| match i {
        WorkItem::Input(inp) => inp.source == "-",
        WorkItem::Group(inner) => items_have_stdin_input(inner),
        _ => false,
    })
}

fn parse_header(s: &str) -> Option<(String, String)> {
    let (k, v) = s.split_once(':')?;
    Some((k.trim().to_string(), v.trim().to_string()))
}

fn parse_form_field(spec: &str) -> Result<FormField, String> {
    let (name, mut value) = spec
        .split_once('=')
        .ok_or_else(|| format!("invalid form field `{}` (expected name=value)", spec))?;
    let mut is_file = false;
    let mut filename = None;
    let mut content_type = None;
    // Trailing ;type=... and ;filename=... modifiers.
    loop {
        if let Some(pos) = value.rfind(';') {
            let suffix = &value[pos + 1..];
            if let Some(ct) = suffix.strip_prefix("type=") {
                content_type = Some(ct.to_string());
                value = &value[..pos];
                continue;
            }
            if let Some(fn_) = suffix.strip_prefix("filename=") {
                filename = Some(fn_.to_string());
                value = &value[..pos];
                continue;
            }
        }
        break;
    }
    if let Some(rest) = value.strip_prefix('@') {
        is_file = true;
        value = rest;
    } else if let Some(rest) = value.strip_prefix('<') {
        if let Ok(content) = std::fs::read_to_string(rest) {
            return Ok(FormField {
                name: name.to_string(),
                value: content,
                is_file: false,
                filename,
                content_type,
            });
        }
        return Err(format!("cannot read form file `{}`", rest));
    }
    Ok(FormField {
        name: name.to_string(),
        value: value.to_string(),
        is_file,
        filename,
        content_type,
    })
}

fn take_value(args: &[String], i: &mut usize, inline: Option<String>, opt_name: &str) -> Result<String, String> {
    if let Some(v) = inline {
        return Ok(v);
    }
    if *i + 1 >= args.len() {
        return Err(format!("option --{} requires a value", opt_name));
    }
    *i += 1;
    Ok(args[*i].clone())
}

fn read_extract_file(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("cannot read extract file `{}`: {}", path, e))
}

/// Locate --stdin-encoding before stdin is decoded. Option parsing needs the
/// decoded stdin for `-e -`, request bodies and the implicit input page, so
/// the encoding cannot wait until the normal option loop reaches the flag.
fn prescan_stdin_encoding(args: &[String]) -> Option<String> {
    let mut encoding = None;
    let mut i = 0;
    while i < args.len() {
        if let Some(value) = args[i].strip_prefix("--stdin-encoding=") {
            encoding = Some(value.to_string());
        } else if args[i] == "--stdin-encoding" && i + 1 < args.len() {
            encoding = Some(args[i + 1].clone());
            i += 1;
        }
        i += 1;
    }
    encoding
}

pub fn parse_cli(cli_args: &[String]) -> Result<CliOutcome, String> {
    let mut args: Vec<String> = Vec::new();
    if let Ok(env_opts) = std::env::var("XIDEL_OPTIONS") {
        if !env_opts.trim().is_empty() {
            args.extend(split_options_line(&env_opts));
        }
    }
    args.extend(cli_args.iter().cloned());
    let raw_args = cli_args.to_vec();

    // Read piped stdin once.  It is used for `-e -`, explicit `-` inputs and
    // as an implicit first input when data is piped and no `-` was named.
    let stdin_encoding = prescan_stdin_encoding(&args);
    let mut stdin_content: Option<String> = None;
    if !std::io::stdin().is_terminal() {
        let mut bytes = Vec::new();
        if std::io::stdin().read_to_end(&mut bytes).is_ok() && !bytes.is_empty() {
            stdin_content = Some(decode_body(&bytes, None, stdin_encoding.as_deref()));
        }
    }

    let mut st = ParserState::new(raw_args.clone());
    st.stdin_content = stdin_content.clone();
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].clone();
        if arg == "[" {
            st.bracket_scopes.push(BracketScope {
                http: st.http.clone(),
                post_consumed: st.post_consumed,
                form_consumed: st.form_consumed,
            });
            st.lists.push(Vec::new());
            i += 1;
            continue;
        }
        if arg == "]" {
            if st.lists.len() <= 1 || st.bracket_scopes.is_empty() {
                return Err("unexpected `]` without matching `[`".into());
            }
            let inner = st.lists.pop().unwrap();
            if let Some(scope) = st.bracket_scopes.pop() {
                st.http = scope.http;
                st.post_consumed = scope.post_consumed;
                st.form_consumed = scope.form_consumed;
            }
            st.items_mut().push(WorkItem::Group(inner));
            i += 1;
            continue;
        }
        if arg == "--" {
            for src in args.iter().skip(i + 1).cloned().collect::<Vec<_>>() {
                st.add_input(src);
            }
            break;
        }
        if arg.starts_with("--") {
            let (name, inline) = split_long(&arg);
            match name.as_str() {
                "help" | "usage" => return Ok(CliOutcome::Help(help_text())),
                "version" => return Ok(CliOutcome::Version(version_text())),
                "extract" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let kind = st.extract_kind;
                    let v = st.expression_value(v);
                    st.add_extract(v, kind);
                }
                "extract-file" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let (content, base) = if v == "-" {
                        st.stdin_used_for_expr = true;
                        (st.stdin_content.clone().unwrap_or_default(), None)
                    } else {
                        let base = std::path::Path::new(&v)
                            .parent()
                            .map(|p| p.to_string_lossy().to_string())
                            .filter(|p| !p.is_empty());
                        (read_extract_file(&v)?, base)
                    };
                    let kind = st.extract_kind;
                    st.add_extract_with_base(content, kind, base);
                }
                "template-file" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let (content, base) = if v == "-" {
                        st.stdin_used_for_expr = true;
                        (st.stdin_content.clone().unwrap_or_default(), None)
                    } else {
                        let base = std::path::Path::new(&v)
                            .parent()
                            .map(|p| p.to_string_lossy().to_string())
                            .filter(|p| !p.is_empty());
                        (read_extract_file(&v)?, base)
                    };
                    st.add_extract_with_base(content, ExtractKind::MultiPage, base);
                }
                "extract-kind" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let kind = ExtractKind::parse(&v).ok_or_else(|| format!("unknown extract kind `{}`", v))?;
                    st.extract_kind = kind;
                    if !future_has_extract(&args, i) {
                        if let Some(e) = st.last_extract_mut() {
                            e.kind = kind;
                        }
                    }
                }
                "extract-exclude" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let list: Vec<String> = v
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    st.extract_exclude = list.clone();
                    if !future_has_extract(&args, i) {
                        if let Some(e) = st.last_extract_mut() {
                            e.exclude = list;
                        }
                    }
                }
                "extract-include" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let list: Vec<String> = v
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    st.extract_include = list.clone();
                    if !future_has_extract(&args, i) {
                        if let Some(e) = st.last_extract_mut() {
                            e.include = list;
                        }
                    }
                }
                "css" | "xpath" | "xpath2" | "xpath3" | "xpath3.0" | "xpath3.1" | "xquery"
                | "xquery1" | "xquery3" | "xquery3.0" | "xquery3.1" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let kind = if name == "css" {
                        ExtractKind::Css
                    } else if name.starts_with("xquery") {
                        ExtractKind::XQuery
                    } else {
                        ExtractKind::XPath
                    };
                    let version = match name.as_str() {
                        "xpath2" | "xquery1" => Some("1.0"),
                        "xpath3" | "xpath3.0" | "xquery3" | "xquery3.0" => Some("3.0"),
                        "xpath3.1" | "xquery3.1" => Some("3.1"),
                        _ => None,
                    };
                    let v = st.expression_value(v);
                    let v = match version {
                        Some(version) => format!("xquery version \"{}\"; {}", version, v),
                        None => v,
                    };
                    st.add_extract(v, kind);
                }
                "template-action" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.template_action = Some(v.clone());
                    if !future_has_extract(&args, i) {
                        if let Some(e) = st.last_extract_mut() {
                            e.template_action = Some(v);
                        }
                    }
                }
                "module" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    if let Some((prefix, path)) = v.split_once('=') {
                        st.runtime_config.cli_modules.push((Some(prefix.to_string()), path.to_string()));
                    } else {
                        st.runtime_config.cli_modules.push((None, v));
                    }
                }
                "module-path" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.runtime_config.module_paths.push(v);
                }
                "follow" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let kind = st.follow_kind;
                    let v = st.expression_value(v);
                    st.add_follow(v, kind);
                }
                "follow-file" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let content = if v == "-" {
                        st.stdin_used_for_expr = true;
                        st.stdin_content.clone().unwrap_or_default()
                    } else {
                        read_extract_file(&v)?
                    };
                    let kind = st.follow_kind;
                    st.add_follow(content, kind);
                }
                "follow-kind" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let kind = ExtractKind::parse(&v).ok_or_else(|| format!("unknown follow kind `{}`", v))?;
                    st.follow_kind = kind;
                    if !future_has_follow(&args, i) {
                        if let Some(f) = st.last_follow_mut() {
                            f.kind = kind;
                        }
                    }
                }
                "follow-exclude" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let list: Vec<String> = v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                    st.follow_exclude = list.clone();
                    if !future_has_follow(&args, i) {
                        if let Some(f) = st.last_follow_mut() {
                            f.exclude = list;
                        }
                    }
                }
                "follow-include" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let list: Vec<String> = v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                    st.follow_include = list.clone();
                    if !future_has_follow(&args, i) {
                        if let Some(f) = st.last_follow_mut() {
                            f.include = list;
                        }
                    }
                }
                "follow-level" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let level: usize = v.parse().map_err(|_| format!("invalid follow level `{}`", v))?;
                    st.follow_level = level;
                    if !future_has_follow(&args, i) {
                        if let Some(f) = st.last_follow_mut() {
                            f.level = level;
                        }
                    }
                }
                "allow-repetitions" => {
                    st.allow_repetitions = true;
                }
                "download" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.items_mut().push(WorkItem::Download(crate::program::DownloadSpec {
                        destination: v,
                    }));
                }
                "wait" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.http.wait_seconds = v.parse::<f64>().ok();
                }
                "user-agent" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.http.user_agent = Some(v);
                }
                "proxy" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.http.proxy = Some(v);
                }
                "post" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let v = if v == "-" {
                        st.stdin_used_for_request = true;
                        st.stdin_content
                            .clone()
                            .unwrap_or_default()
                            .trim_end_matches(['\r', '\n'])
                            .to_string()
                    } else {
                        v
                    };
                    if v.is_empty() {
                        st.http.post_data = Some(String::new());
                        st.post_consumed = false;
                    } else if let Some(rest) = v.strip_prefix('&') {
                        match &mut st.http.post_data {
                            Some(p) if p.is_empty() => *p = rest.to_string(),
                            Some(p) => {
                                p.push('&');
                                p.push_str(rest);
                            }
                            None => st.http.post_data = Some(rest.to_string()),
                        }
                        st.post_consumed = false;
                    } else if st.post_consumed {
                        st.http.post_data = Some(v);
                        st.post_consumed = false;
                    } else if let Some(p) = st.http.post_data.as_mut() {
                        if p.is_empty() {
                            *p = v;
                        } else {
                            p.push('&');
                            p.push_str(&v);
                        }
                    } else {
                        st.http.post_data = Some(v);
                        st.post_consumed = false;
                    }
                }
                "form" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    if st.form_consumed {
                        st.http.form.clear();
                        st.form_consumed = false;
                    }
                    if !v.is_empty() {
                        st.http.form.push(parse_form_field(&v)?);
                    }
                }
                "method" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let v = if v == "-" {
                        st.stdin_used_for_request = true;
                        st.stdin_content
                            .clone()
                            .unwrap_or_default()
                            .trim()
                            .to_string()
                    } else {
                        v
                    };
                    st.http.method = Some(v);
                }
                "header" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    if v.is_empty() {
                        st.http.headers.clear();
                    } else if let Some(h) = parse_header(v.trim_start_matches('&')) {
                        st.http.headers.push(h);
                    } else {
                        return Err(format!("invalid header `{}` (expected Name: value)", v));
                    }
                }
                "load-cookies" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.load_cookies.push(v);
                }
                "save-cookies" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.save_cookies = Some(v);
                }
                "print-received-headers" => {
                    st.print_headers = true;
                }
                "compressed" => {
                    st.http.compressed = true;
                }
                "raw-url" => {
                    st.http.raw_url = true;
                }
                "error-handling" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.http.error_handling = Some(v);
                }
                "no-check-certificate" => {
                    st.http.allow_insecure = true;
                }
                "ca-certificate" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.http.ca_certificate = Some(v);
                }
                "ca-directory" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.http.ca_directory = Some(v);
                }
                "timeout" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let seconds = v
                        .trim()
                        .parse::<f64>()
                        .map_err(|_| format!("invalid timeout `{}` (expected seconds)", v))?;
                    if !seconds.is_finite() || seconds <= 0.0 {
                        return Err("timeout must be a positive number of seconds".into());
                    }
                    st.http.timeout_seconds = Some(seconds);
                }
                "silent" | "quiet" => {
                    st.silent = true;
                }
                "verbose" => {
                    st.verbose = true;
                }
                "default-variable-name" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.output.default_variable_name = v;
                }
                "print-variables" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let normalized = v.trim().to_ascii_lowercase();
                    if !matches!(normalized.as_str(), "log" | "final" | "condensed-log") {
                        return Err(format!(
                            "unknown print-variables mode `{}` (expected log, final or condensed-log)",
                            v
                        ));
                    }
                    st.output.print_variables = normalized;
                }
                "print-type-annotations" => {
                    st.output.print_type_annotations = true;
                }
                "hide-variable-names" => {
                    st.output.hide_variable_names = true;
                }
                "variable" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    for part in v.split(',') {
                        let part = part.trim();
                        if part.is_empty() {
                            continue;
                        }
                        if let Some((n, val)) = part.split_once('=') {
                            st.runtime_config.cli_variables.insert(n.trim().to_string(), val.to_string());
                        } else {
                            let val = std::env::var(part).unwrap_or_default();
                            st.runtime_config.cli_variables.insert(part.to_string(), val);
                        }
                    }
                }
                "xmlns" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    for binding in v.split(',') {
                        let Some((prefix, uri)) = binding.trim().split_once('=') else {
                            return Err(format!(
                                "invalid namespace declaration `{}` (expected prefix=uri)",
                                binding
                            ));
                        };
                        let prefix = prefix.trim();
                        let uri = uri.trim();
                        if prefix.is_empty() || uri.is_empty() {
                            return Err(format!(
                                "invalid namespace declaration `{}` (expected prefix=uri)",
                                binding
                            ));
                        }
                        st.runtime_config
                            .cli_namespaces
                            .insert(prefix.to_string(), uri.to_string());
                    }
                }
                "output-node-format" | "printed-node-format" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.output.node_format = NodeFormat::parse(&v).ok_or_else(|| format!("unknown output node format `{}`", v))?;
                    st.output.node_format_explicit = true;
                }
                "output-json-indent" | "printed-json-format" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    match v.to_ascii_lowercase().as_str() {
                        "compact" => st.output.json_compact = true,
                        "pretty" | "indent" | "indented" => st.output.json_compact = false,
                        _ => return Err(format!("unknown JSON output format `{}`", v)),
                    }
                }
                "output-node-indent" => {
                    if let Some(value) = inline.as_deref() {
                        let width = value
                            .trim()
                            .parse::<usize>()
                            .map_err(|_| format!("invalid indentation width `{}`", value))?;
                        st.output.indent_nodes = true;
                        st.output.indent_width = width;
                    } else {
                        st.output.indent_nodes = true;
                    }
                }
                "output-format" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.output.format = OutputFormat::parse(&v).ok_or_else(|| format!("unknown output format `{}`", v))?;
                }
                "output-encoding" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.output.output_encoding = Some(v);
                }
                "output-declaration" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.output.declaration = Some(v);
                }
                "output-separator" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.output.separator = v;
                }
                "output-header" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.output.header = Some(v);
                }
                "output-footer" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.output.footer = Some(v);
                }
                "output-key-order" => {
                    let _ = take_value(&args, &mut i, inline, &name)?;
                }
                "color" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.output.color = v;
                }
                "stdin-encoding" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.runtime_config.stdin_encoding = Some(v);
                }
                "input-format" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    let f = InputFormat::parse(&v).ok_or_else(|| format!("unknown input format `{}`", v))?;
                    st.input_format = f;
                    if !future_has_positional(&args, i) {
                        if let Some(inp) = st.last_input_mut() {
                            inp.format = f;
                        }
                    }
                }
                "xml" | "html" => {
                    let is_html = name == "html";
                    let f = if is_html { InputFormat::Html } else { InputFormat::Xml };
                    st.input_format = f;
                    st.output.format = if is_html { OutputFormat::Html } else { OutputFormat::Xml };
                    if !future_has_positional(&args, i) {
                        if let Some(inp) = st.last_input_mut() {
                            inp.format = f;
                        }
                    }
                }
                "in-place" => {
                    st.in_place = inline
                        .as_deref()
                        .map(|value| {
                            !matches!(
                                value.to_ascii_lowercase().as_str(),
                                "false" | "0" | "no" | "off"
                            )
                        })
                        .unwrap_or(true);
                }
                "json-mode" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.runtime_config.json_mode = v;
                }
                "dot-notation" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.runtime_config.dot_notation = Some(!matches!(
                        v.to_ascii_lowercase().as_str(),
                        "off" | "false" | "0" | "no"
                    ));
                }
                "no-json" => {
                    st.runtime_config.no_json = true;
                }
                "no-dot-notation" => {
                    let val = inline.clone().unwrap_or_else(|| "true".to_string());
                    let disabled = !matches!(
                        val.to_ascii_lowercase().as_str(),
                        "false" | "0" | "no"
                    );
                    if disabled {
                        st.runtime_config.dot_notation = Some(false);
                    }
                }
                "no-extended-strings" => {
                    st.runtime_config.no_extended_strings = true;
                }
                "no-extended-json" => {
                    st.runtime_config.no_extended_json = true;
                }
                "no-json-literals" => {
                    let val = inline.clone().unwrap_or_else(|| "true".to_string());
                    let b = !matches!(val.to_ascii_lowercase().as_str(), "false" | "0" | "no");
                    st.runtime_config.no_json_literals = b;
                    st.runtime_config.no_json_literals_explicit = Some(b);
                }
                "disable-no-extended-json" => {}
                "only-json-objects" | "strict-namespaces" | "no-optimizations"
                | "deprecated-string-options" | "deprecated-trim-nodes" | "debug-arguments"
                | "trace" | "trace-stack" | "trace-context" => {}
                "strict-type-checking" => {
                    st.runtime_config.strict_type_checking = true;
                }
                "ignore-namespaces" => {
                    st.runtime_config.ignore_namespaces = true;
                }
                "input" | "data" => {
                    let v = take_value(&args, &mut i, inline, &name)?;
                    st.add_input(v);
                }
                other => {
                    return Err(format!("unknown option `--{}`", other));
                }
            }
            i += 1;
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 && arg != "-" {
            let chars: Vec<char> = arg[1..].chars().collect();
            let ch = chars[0];
            let mut inline_short = (chars.len() > 1).then(|| chars[1..].iter().collect::<String>());
            if let Some(v) = inline_short.take() {
                inline_short = Some(v.strip_prefix('=').unwrap_or(&v).to_string());
            }
            match ch {
                'h' => return Ok(CliOutcome::Help(help_text())),
                'e' => {
                    let v = take_value(&args, &mut i, inline_short, "extract")?;
                    let kind = st.extract_kind;
                    let v = st.expression_value(v);
                    st.add_extract(v, kind);
                }
                'f' => {
                    let v = take_value(&args, &mut i, inline_short, "follow")?;
                    let kind = st.follow_kind;
                    let v = st.expression_value(v);
                    st.add_follow(v, kind);
                }
                'd' => {
                    let v = take_value(&args, &mut i, inline_short, "post")?;
                    let v = if v == "-" {
                        st.stdin_used_for_request = true;
                        st.stdin_content
                            .clone()
                            .unwrap_or_default()
                            .trim_end_matches(['\r', '\n'])
                            .to_string()
                    } else {
                        v
                    };
                    if v.is_empty() {
                        st.http.post_data = Some(String::new());
                        st.post_consumed = false;
                    } else if let Some(rest) = v.strip_prefix('&') {
                        match &mut st.http.post_data {
                            Some(p) if p.is_empty() => *p = rest.to_string(),
                            Some(p) => {
                                p.push('&');
                                p.push_str(rest);
                            }
                            None => st.http.post_data = Some(rest.to_string()),
                        }
                        st.post_consumed = false;
                    } else if st.post_consumed {
                        st.http.post_data = Some(v);
                        st.post_consumed = false;
                    } else if let Some(p) = st.http.post_data.as_mut() {
                        if p.is_empty() {
                            *p = v;
                        } else {
                            p.push('&');
                            p.push_str(&v);
                        }
                    } else {
                        st.http.post_data = Some(v);
                        st.post_consumed = false;
                    }
                }
                'F' => {
                    let v = take_value(&args, &mut i, inline_short, "form")?;
                    if st.form_consumed {
                        st.http.form.clear();
                        st.form_consumed = false;
                    }
                    if !v.is_empty() {
                        st.http.form.push(parse_form_field(&v)?);
                    }
                }
                'H' => {
                    let v = take_value(&args, &mut i, inline_short, "header")?;
                    if v.is_empty() {
                        st.http.headers.clear();
                    } else if let Some(h) = parse_header(v.trim_start_matches('&')) {
                        st.http.headers.push(h);
                    } else {
                        return Err(format!("invalid header `{}` (expected Name: value)", v));
                    }
                }
                'X' => {
                    let v = take_value(&args, &mut i, inline_short, "method")?;
                    let v = if v == "-" {
                        st.stdin_used_for_request = true;
                        st.stdin_content
                            .clone()
                            .unwrap_or_default()
                            .trim()
                            .to_string()
                    } else {
                        v
                    };
                    st.http.method = Some(v);
                }
                'A' => {
                    let v = take_value(&args, &mut i, inline_short, "user-agent")?;
                    st.http.user_agent = Some(v);
                }
                's' | 'q' => {
                    st.silent = true;
                }
                other => {
                    return Err(format!("unknown short option `-{}`", other));
                }
            }
            i += 1;
            continue;
        }
        // A query file (.xq/.xquery) passed as an input is evaluated as an
        // XQuery expression, matching Xidel's behaviour.  Its directory is
        // used to resolve relative module imports.
        {
            let p = std::path::Path::new(&arg);
            let is_query_ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("xq") || e.eq_ignore_ascii_case("xquery"))
                .unwrap_or(false);
            if is_query_ext && p.is_file() {
                if let Ok(content) = std::fs::read_to_string(p) {
                    let base = p
                        .parent()
                        .map(|d| d.to_string_lossy().to_string())
                        .filter(|d| !d.is_empty());
                    st.add_extract_with_base(content, ExtractKind::XQuery, base);
                    i += 1;
                    continue;
                }
            }
        }
        // Positional input source (including bare "-" for stdin).
        st.add_input(arg);
        i += 1;
    }

    if st.lists.len() != 1 {
        return Err("missing closing `]` for a group".into());
    }
    let mut items = st.lists.pop().unwrap();
    // Pipelines with redirected stdin but no explicit `-` source use stdin as
    // an implicit first data source (except when stdin supplied an expression).
    if let Some(content) = stdin_content.clone() {
        if !st.stdin_used_for_expr
            && !st.stdin_used_for_request
            && !items_have_stdin_input(&items)
            && !content.is_empty()
        {
            items.insert(
                0,
                WorkItem::Input(InputSpec {
                    source: "-".into(),
                    http: RequestOptions::default(),
                    format: InputFormat::Auto,
                    encoding: None,
                }),
            );
        }
    }
    let program = build_program(items);

    let stdin_for_read = if !st.stdin_used_for_expr && !st.stdin_used_for_request {
        stdin_content.clone()
    } else {
        None
    };
    let mut runtime_config = st.runtime_config;
    runtime_config.input_format = st.input_format;
    runtime_config.print_type_annotations = st.output.print_type_annotations;
    runtime_config.raw_args = raw_args;
    runtime_config.json_mode = runtime_config.json_mode.clone();
    runtime_config.stdin_content = stdin_content;
    runtime_config.stdin_read_content = stdin_for_read;
    let engine_options = EngineOptions {
        allow_repetitions: st.allow_repetitions,
        silent: st.silent,
        verbose: st.verbose,
        print_received_headers: st.print_headers,
    };
    Ok(CliOutcome::Run(Cli {
        program,
        output: st.output,
        runtime_config,
        engine_options,
        load_cookies: st.load_cookies,
        save_cookies: st.save_cookies,
        in_place: st.in_place,
        http_defaults: st.http,
    }))
}
