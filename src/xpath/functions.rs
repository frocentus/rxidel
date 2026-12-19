//! Built-in function library.

use std::cmp::Ordering;
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Local, Timelike};

use crate::css;
use crate::dom::{escape_text, InputFormat, NodeKindTag, NodeRef};
use crate::http::{decode_body, RequestOptions};
use crate::runtime::{percent_decode, Page, Runtime};
use crate::value::*;
use crate::xpath::ast::{BinaryOp, Expr, FunctionKind, FunctionValue, Param};
use crate::xpath::eval::{compare_items_pub, normalize_function_name, numeric_item, EvalCtx, XError};

type XResult<T> = Result<T, XError>;

/// JSON null representation matching the selected JSON mode; legacy `json()`
/// follows the same representation as the JSON input document.
fn json_value_for_mode(runtime: &Runtime, v: &serde_json::Value) -> Sequence {
    let legacy = matches!(
        runtime.config.json_mode.to_ascii_lowercase().as_str(),
        "jsoniq" | "deprecated"
    );
    if legacy {
        vec![json_to_item(v)]
    } else {
        json_to_sequence(v)
    }
}

fn err(code: &str, msg: impl Into<String>) -> XError {
    XError::new(code, msg)
}

fn first(args: &[Sequence], i: usize) -> Option<&Item> {
    args.get(i).and_then(|s| s.first())
}

fn arg_or_empty(args: &[Sequence], i: usize) -> &[Item] {
    args.get(i).map(|s| s.as_slice()).unwrap_or(&[])
}

/// String argument, falling back to the context item when omitted.
fn s_or_ctx(args: &[Sequence], i: usize, ctx: &EvalCtx) -> String {
    if i < args.len() {
        first(args, i).map(|it| it.string_value()).unwrap_or_default()
    } else {
        ctx.context_item().map(|it| it.string_value()).unwrap_or_default()
    }
}

fn s_arg(args: &[Sequence], i: usize) -> String {
    first(args, i).map(|it| it.string_value()).unwrap_or_default()
}

fn one_string(args: &[Sequence], i: usize, fname: &str) -> XResult<String> {
    if i >= args.len() || args[i].is_empty() {
        return Ok(String::new());
    }
    if args[i].len() > 1 {
        return Err(err("XPTY0004", format!("{} expects a single string", fname)));
    }
    Ok(args[i][0].string_value())
}

fn number_arg(args: &[Sequence], i: usize, default: f64) -> f64 {
    first(args, i)
        .and_then(|it| it.to_number())
        .unwrap_or(default)
}

fn int_arg(args: &[Sequence], i: usize, default: i64) -> i64 {
    first(args, i).and_then(|it| it.to_i64()).unwrap_or(default)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaseFold {
    None,
    Ascii,
    Unicode,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CollationMode {
    case_fold: CaseFold,
    strip_accents: bool,
    ignore_hyphens: bool,
}

fn collation_mode(uri: &str) -> XResult<CollationMode> {
    if uri.is_empty()
        || uri == "http://www.w3.org/2005/xpath-functions/collation/codepoint"
    {
        return Ok(CollationMode {
            case_fold: CaseFold::None,
            strip_accents: false,
            ignore_hyphens: false,
        });
    }
    if uri == "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive" {
        return Ok(CollationMode {
            case_fold: CaseFold::Ascii,
            strip_accents: false,
            ignore_hyphens: false,
        });
    }
    if uri.starts_with("http://www.w3.org/2013/collation/UCA?") {
        let options = uri.split_once('?').map(|(_, options)| options).unwrap_or("");
        let option = |key: &str| {
            options
                .split([';', '&'])
                .find_map(|part| part.strip_prefix(key).and_then(|value| value.strip_prefix('=')))
        };
        if option("numeric") == Some("yes") {
            return Err(err(
                "FOCH0004",
                "UCA numeric collation is not supported",
            ));
        }
        let strength = option("strength").unwrap_or("tertiary");
        return Ok(CollationMode {
            case_fold: if matches!(strength, "primary" | "secondary") {
                CaseFold::Unicode
            } else {
                CaseFold::None
            },
            strip_accents: strength == "primary",
            ignore_hyphens: option("alternate") == Some("blanked"),
        });
    }
    Err(err("FOCH0002", format!("unsupported collation `{}`", uri)))
}

fn string_relation(
    args: &[Sequence],
    collation_arg: usize,
    left: &str,
    right: &str,
    relation: impl FnOnce(&str, &str) -> bool,
) -> XResult<bool> {
    let mode = if args.len() > collation_arg {
        collation_mode(&s_arg(args, collation_arg))?
    } else {
        CollationMode {
            case_fold: CaseFold::None,
            strip_accents: false,
            ignore_hyphens: false,
        }
    };
    fn normalize(value: &str, mode: CollationMode) -> String {
        let folded = match mode.case_fold {
            CaseFold::None => value.to_string(),
            CaseFold::Ascii => value.to_ascii_lowercase(),
            CaseFold::Unicode => value.to_lowercase(),
        };
        let decomposed: String = if mode.strip_accents {
            use unicode_normalization::UnicodeNormalization;
            folded
                .nfd()
                .filter(|character| !unicode_normalization::char::is_combining_mark(*character))
                .collect()
        } else {
            folded
        };
        if mode.ignore_hyphens {
            decomposed.replace('-', "")
        } else {
            decomposed
        }
    }
    Ok(relation(&normalize(left, mode), &normalize(right, mode)))
}

fn ctx_node(args: &[Sequence], ctx: &EvalCtx) -> Option<NodeRef> {
    if let Some(it) = first(args, 0) {
        return it.as_node().cloned();
    }
    ctx.context_item().and_then(|it| it.as_node().cloned())
}

fn node_arg_or_err(args: &[Sequence], ctx: &EvalCtx, fname: &str) -> XResult<NodeRef> {
    ctx_node(args, ctx).ok_or_else(|| err("XPTY0004", format!("{} requires a node argument", fname)))
}

fn schema_code_is_string(code: xsd_schema::XmlTypeCode) -> bool {
    use xsd_schema::XmlTypeCode::*;
    matches!(
        code,
        String
            | NormalizedString
            | Token
            | Language
            | NmToken
            | Name
            | NCName
            | Id
            | IdRef
            | Entity
            | AnyUri
    )
}

/// XDM string value of a schema-typed node. Ignorable whitespace-only text
/// nodes in element-only content do not contribute to the typed string value.
fn schema_string_value(node: &NodeRef) -> String {
    if node.is_text() {
        return node.string_value();
    }
    let mut out = String::new();
    for child in node.children() {
        if child.is_text() && child.string_value().chars().all(|ch| ch.is_whitespace()) {
            continue;
        }
        out.push_str(&schema_string_value(&child));
    }
    out
}

fn ctx_size_based<F>(args: &[Sequence], ctx: &EvalCtx, mut f: F) -> Sequence
where
    F: FnMut(&Item, usize, usize) -> Sequence,
{
    if let Some(seq) = args.first() {
        let size = seq.len();
        let mut out = Vec::new();
        for (i, it) in seq.iter().enumerate() {
            out.extend(f(it, i + 1, size));
        }
        out
    } else if let Some(it) = ctx.context_item() {
        // Functions such as name()/string() called without arguments operate on
        // the context item as a whole, not item by item.
        f(it, ctx.position(), ctx.size())
    } else {
        Vec::new()
    }
}

fn substring_f64(input: &str, start: f64, length: Option<f64>) -> String {
    let chars: Vec<char> = input.chars().collect();
    let start_r = if start.is_nan() { f64::NAN } else { start.round() };
    if start_r.is_nan() {
        return String::new();
    }
    let end_r = match length {
        Some(l) => {
            if l.is_nan() {
                return String::new();
            }
            start_r + l.round()
        }
        None => f64::INFINITY,
    };
    let mut out = String::new();
    for (idx, ch) in chars.iter().enumerate() {
        let pos = idx as f64 + 1.0;
        if pos >= start_r && pos < end_r {
            out.push(*ch);
        }
    }
    out
}

fn build_regex(pattern: &str, flags: &str) -> Result<regex::Regex, String> {
    let mut pat = pattern.to_string();
    let mut ci = false;
    let mut ml = false;
    let mut dotall = false;
    let mut ws = false;
    let mut literal = false;
    for f in flags.chars() {
        match f {
            'i' => ci = true,
            'm' => ml = true,
            's' => dotall = true,
            'x' => ws = true,
            'q' => literal = true,
            'g' | 'u' | 'c' | 'd' | 'w' => {}
            _ => return Err(format!("invalid regular expression flag `{}`", f)),
        }
    }
    if literal {
        pat = regex::escape(&pat);
    }
    // XPath regex has no Rust-specific named classes; common patterns work
    // directly. Remove unsupported \i, \c shorthands in favour of \p classes.
    pat = pat.replace("\\i", "[A-Za-z_]").replace("\\c", "[A-Za-z0-9._:-]");
    let mut b = regex::RegexBuilder::new(&pat);
    b.case_insensitive(ci).multi_line(ml).dot_matches_new_line(dotall).ignore_whitespace(ws);
    b.build().map_err(|e| format!("invalid regular expression: {}", e))
}

const REGEX_CACHE_LIMIT: usize = 256;

fn cached_regex(
    runtime: &mut Runtime,
    pattern: &str,
    flags: &str,
) -> Result<regex::Regex, String> {
    let key = (pattern.to_string(), flags.to_string());
    if let Some(compiled) = runtime.regex_cache.get(&key) {
        return Ok(compiled.clone());
    }
    let compiled = build_regex(pattern, flags)?;
    if runtime.regex_cache.len() < REGEX_CACHE_LIMIT {
        runtime.regex_cache.insert(key, compiled.clone());
    }
    Ok(compiled)
}

fn encode_uri_component(s: &str, keep: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        let c = *b as char;
        if c.is_ascii_alphanumeric() || keep.contains(c) {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn current_dt_string() -> String {
    let now = Local::now();
    now.format("%Y-%m-%dT%H:%M:%S%.3f%:z").to_string()
}

fn bool_arg(args: &[Sequence], i: usize, default: bool) -> bool {
    match first(args, i) {
        Some(Item::Bool(b)) => *b,
        Some(Item::String(s)) => s.eq_ignore_ascii_case("true") || s == "1",
        Some(Item::Int(i)) => *i != 0,
        _ => default,
    }
}

fn singleton_map(args: &[Sequence], i: usize, fname: &str) -> XResult<Vec<(String, Sequence)>> {
    match first(args, i) {
        Some(Item::Object(p)) => Ok(p.clone()),
        Some(_) => Err(err("XPTY0004", format!("{} expects a map/object", fname))),
        None => Ok(Vec::new()),
    }
}

fn key_string_from_item(item: &Item) -> String {
    item.string_value()
}

fn array_arg(args: &[Sequence], i: usize, fname: &str) -> XResult<Vec<Sequence>> {
    match first(args, i) {
        Some(Item::Array(m)) => Ok(m.clone()),
        Some(_) => Err(err("XPTY0004", format!("{} expects an array", fname))),
        None => Ok(Vec::new()),
    }
}

fn callback_call(
    runtime: &mut Runtime,
    func_seq: &Sequence,
    args: Vec<Sequence>,
    ctx: &EvalCtx,
    name: &str,
) -> XResult<Sequence> {
    match func_seq.first() {
        Some(Item::Function(f)) => runtime.call_function_value(&f.clone(), args, ctx),
        Some(Item::String(fname)) => runtime.call_function(fname, args, ctx),
        _ => Err(err("XPTY0004", format!("{} expects a function item", name))),
    }
}

// ---------------------------------------------------------------------------
// Main dispatch
// ---------------------------------------------------------------------------

pub fn call_builtin(runtime: &mut Runtime, name: &str, args: Vec<Sequence>, ctx: &EvalCtx) -> XResult<Sequence> {
    let name = normalize_function_name(name);
    let (prefix, local) = match name.split_once(':') {
        Some((p, l)) => (p, l),
        None => ("", name.as_str()),
    };
    if prefix.is_empty() && local.starts_with("__rx_rng_") {
        return rng_encoded_call(local, &args);
    }
    if prefix == "fn" && local == "transform" {
        return standard_transform_builtin(&args);
    }
    match prefix {
        "xs" => return xs_constructor(local, &args, runtime.config.print_type_annotations),
        "math" => return math_function(local, &args),
        "map" => return map_function(local, &args, runtime, ctx),
        "array" => return array_function(local, &args, runtime, ctx),
        "jn" | "libjn" | "jsoniq" => {
            if matches!(local, "members" | "values") {
                return Ok(json_members_owned(args));
            }
            return json_function(local, &args, runtime, ctx);
        }
        "file" => return file_function(local, &args, runtime),
        "x" => {
            if let Some(res) = xidel_prefixed(local, &args, runtime, ctx)? {
                return Ok(res);
            }
        }
        _ => {}
    }
    match local {
        // ---- context / boolean / sequence basics ----
        "position" => Ok(vec![Item::Int(ctx.position() as i64)]),
        "last" => Ok(vec![Item::Int(ctx.size() as i64)]),
        "count" => Ok(vec![Item::Int(arg_or_empty(&args, 0).len() as i64)]),
        "empty" => {
            if args.len() != 1 {
                return Err(err("XPST0017", "empty expects exactly one argument"));
            }
            Ok(vec![Item::Bool(args[0].is_empty())])
        }
        "exists" => {
            if args.len() != 1 {
                return Err(err("XPST0017", "exists expects exactly one argument"));
            }
            Ok(vec![Item::Bool(!args[0].is_empty())])
        }
        "boolean" => {
            if args.len() != 1 {
                return Err(err("XPST0017", "boolean expects exactly one argument"));
            }
            Ok(vec![Item::Bool(runtime.effective_boolean(&args[0])?)])
        }
        "not" => {
            if args.len() != 1 {
                return Err(err("XPST0017", "not expects exactly one argument"));
            }
            Ok(vec![Item::Bool(!runtime.effective_boolean(&args[0])?)])
        }
        "true" => {
            if !args.is_empty() {
                return Err(err("XPST0017", "true expects no arguments"));
            }
            Ok(vec![Item::Bool(true)])
        }
        "false" => {
            if !args.is_empty() {
                return Err(err("XPST0017", "false expects no arguments"));
            }
            Ok(vec![Item::Bool(false)])
        }

        // ---- strings ----
        "string" => {
            if let Some(seq) = args.first() {
                if seq.is_empty() {
                    Ok(vec![Item::String(String::new())])
                } else {
                    Ok(vec![Item::String(seq[0].string_value())])
                }
            } else {
                Ok(vec![Item::String(
                    ctx.context_item().map(|i| i.string_value()).unwrap_or_default(),
                )])
            }
        }
        "data" => {
            let seq = args.first().cloned().unwrap_or_default();
            atomize(&seq).map(|v| v.into_iter().map(|i| Item::String(i.string_value())).collect()).map_err(|e| err("FOTY0013", e))
        }
        "number" => {
            let item = if let Some(it) = first(&args, 0) {
                Some(it.clone())
            } else {
                ctx.context_item().cloned()
            };
            let n = item.and_then(|i| i.to_number()).unwrap_or(f64::NAN);
            Ok(vec![Item::Float(n)])
        }
        "string-length" => {
            if args.len() > 1 {
                return Err(err("XPST0017", "string-length expects at most one argument"));
            }
            if args.is_empty() && ctx.context_item().is_none() {
                return Err(err("XPDY0002", "string-length requires a context item"));
            }
            if args.len() == 1 && args[0].len() > 1 {
                return Err(err("XPTY0004", "string-length expects at most one string item"));
            }
            if args.len() == 1
                && matches!(args[0].first().map(Item::untyped), Some(Item::Function(_)))
            {
                return Err(err("FOTY0013", "string-length cannot atomize a function item"));
            }
            let schema_mode = !runtime.schema_types.is_empty();
            let s = if args.len() == 1 {
                if let Some(item) = args[0].first() {
                    if let Some(node) = item.as_node() {
                        if let Some(annotation) = runtime.schema_types.get(&(node.doc.seq, node.id)) {
                            if let Some(code) = annotation {
                                if !schema_code_is_string(*code) {
                                    return Err(err(
                                        "XPTY0004",
                                        "schema-typed value cannot be converted to xs:string",
                                    ));
                                }
                            } else {
                                return Err(err(
                                    "FOTY0012",
                                    "cannot atomize a schema-typed complex element",
                                ));
                            }
                        }
                    } else if schema_mode && !matches!(item.untyped(), Item::String(_)) {
                        return Err(err(
                            "XPTY0004",
                            "string-length argument is not an xs:string in schema-aware mode",
                        ));
                    }
                }
                s_arg(&args, 0)
            } else if let Some(node) = ctx.context_item().and_then(Item::as_node) {
                if runtime.schema_types.contains_key(&(node.doc.seq, node.id)) {
                    schema_string_value(node)
                } else {
                    node.string_value()
                }
            } else {
                s_or_ctx(&args, 0, ctx)
            };
            Ok(vec![Item::Int(s.chars().count() as i64)])
        }
        "normalize-space" => {
            let s = s_or_ctx(&args, 0, ctx);
            let out = s.split_whitespace().collect::<Vec<_>>().join(" ");
            Ok(vec![Item::String(out)])
        }
        "normalize-unicode" => {
            use unicode_normalization::UnicodeNormalization;
            let input = s_or_ctx(&args, 0, ctx);
            let form = if args.len() > 1 {
                s_arg(&args, 1).trim().to_ascii_uppercase()
            } else {
                "NFC".to_string()
            };
            let normalized = match form.as_str() {
                "" => input,
                "NFC" => input.nfc().collect(),
                "NFD" => input.nfd().collect(),
                "NFKC" => input.nfkc().collect(),
                "NFKD" => input.nfkd().collect(),
                _ => return Err(err("FOCH0003", format!("unsupported normalization form `{}`", form))),
            };
            Ok(vec![Item::String(normalized)])
        }
        "analyze-string" => analyze_string(&args),
        "upper-case" => {
            if args.len() != 1 {
                return Err(err("XPST0017", "upper-case expects exactly one argument"));
            }
            Ok(vec![Item::String(s_arg(&args, 0).to_uppercase())])
        }
        "lower-case" => {
            if args.len() != 1 {
                return Err(err("XPST0017", "lower-case expects exactly one argument"));
            }
            Ok(vec![Item::String(s_arg(&args, 0).to_lowercase())])
        }
        "characters" => Ok(s_arg(&args, 0)
            .chars()
            .map(|character| Item::String(character.to_string()))
            .collect()),
        "replicate" => {
            let input = args.first().cloned().unwrap_or_default();
            let count = int_arg(&args, 1, 0).max(0) as usize;
            let mut out = Vec::with_capacity(input.len().saturating_mul(count));
            for _ in 0..count {
                out.extend(input.iter().cloned());
            }
            Ok(out)
        }
        "identity" => Ok(args.first().cloned().unwrap_or_default()),
        "is-NaN" => Ok(vec![Item::Bool(
            first(&args, 0)
                .and_then(|item| item.to_number())
                .map(f64::is_nan)
                .unwrap_or(false),
        )]),
        "parse-integer" => {
            let text = s_arg(&args, 0);
            let radix = int_arg(&args, 1, 10);
            if !(2..=36).contains(&radix) {
                return Err(err("FORG0001", "parse-integer radix must be between 2 and 36"));
            }
            match i64::from_str_radix(text.trim(), radix as u32) {
                Ok(value) => Ok(vec![Item::Int(value)]),
                Err(_) => Ok(Vec::new()),
            }
        }
        "random-number-generator" => {
            let state = match first(&args, 0) {
                Some(item) => rng_seed(item.string_value().as_str()),
                None => SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|duration| duration.as_nanos() as u64)
                    .unwrap_or(0x9e3779b97f4a7c15)
                    ^ 0xa5a5a5a5a5a5a5a5,
            };
            Ok(vec![rng_map(state, 0)])
        }
        "load-xquery-module" => load_xquery_module_builtin(runtime, &args),
        "collection" => collection_builtin(&args, false),
        "uri-collection" => collection_builtin(&args, true),
        "index-where" => {
            let seq = args.first().cloned().unwrap_or_default();
            let func = args.get(1).cloned().unwrap_or_default();
            let mut out = Vec::new();
            for (index, item) in seq.into_iter().enumerate() {
                let selected = callback_call(runtime, &func, vec![vec![item]], ctx, "index-where")?;
                if runtime.effective_boolean(&selected)? {
                    out.push(Item::Int(index as i64 + 1));
                }
            }
            Ok(out)
        }
        "concat" => {
            if args.len() < 2 {
                return Err(err("XPST0017", "concat expects at least two arguments"));
            }
            let mut out = String::new();
            for (i, argument) in args.iter().enumerate() {
                if argument.len() > 1 {
                    return Err(err("XPTY0004", "concat arguments must be single items"));
                }
                if matches!(argument.first().map(Item::untyped), Some(Item::Function(_))) {
                    return Err(err("FOTY0013", "concat cannot atomize a function item"));
                }
                out.push_str(&s_arg(&args, i));
            }
            Ok(vec![Item::String(out)])
        }
        "string-join" => {
            if args.is_empty() || args.len() > 2 {
                return Err(err("XPST0017", "string-join expects one or two arguments"));
            }
            if args.len() == 2 && args[1].len() != 1 {
                return Err(err("XPTY0004", "string-join separator must be a single string"));
            }
            let seq = args.first().cloned().unwrap_or_default();
            let sep = if args.len() > 1 { s_arg(&args, 1) } else { String::new() };
            let joined = json_joined_string(&seq, &sep, runtime.json_implicit_ops())
                .map_err(|e| err("FOTY0013", e))?;
            Ok(vec![Item::String(joined)])
        }
        "join" => {
            let seq = args.first().cloned().unwrap_or_default();
            let sep = if args.len() > 1 { s_arg(&args, 1) } else { " ".to_string() };
            let joined = json_joined_string(&seq, &sep, runtime.json_implicit_ops())
                .map_err(|e| err("FOTY0013", e))?;
            Ok(vec![Item::String(joined)])
        }
        "substring" => {
            let input = one_string(&args, 0, "substring")?;
            let start = number_arg(&args, 1, 1.0);
            let len = if args.len() > 2 {
                Some(number_arg(&args, 2, 0.0))
            } else {
                None
            };
            Ok(vec![Item::String(substring_f64(&input, start, len))])
        }
        "string-to-codepoints" => {
            let s = s_arg(&args, 0);
            Ok(s.chars().map(|c| Item::Int(c as i64)).collect())
        }
        "codepoints-to-string" => {
            let mut out = String::new();
            for it in args.first().map(|s| s.as_slice()).unwrap_or(&[]) {
                let code = it.to_i64().unwrap_or(0) as u32;
                if let Some(c) = char::from_u32(code) {
                    out.push(c);
                }
            }
            Ok(vec![Item::String(out)])
        }
        "translate" => {
            let input = s_arg(&args, 0);
            let map: Vec<char> = s_arg(&args, 1).chars().collect();
            let trans: Vec<char> = s_arg(&args, 2).chars().collect();
            let mut out = String::new();
            for ch in input.chars() {
                if let Some(pos) = map.iter().position(|c| *c == ch) {
                    if pos < trans.len() {
                        out.push(trans[pos]);
                    }
                } else {
                    out.push(ch);
                }
            }
            Ok(vec![Item::String(out)])
        }
        "contains" => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err("XPST0017", "contains has invalid arity"));
            }
            let a = s_arg(&args, 0);
            let b = s_arg(&args, 1);
            Ok(vec![Item::Bool(string_relation(&args, 2, &a, &b, |a, b| a.contains(b))?)])
        }
        "starts-with" => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err("XPST0017", "starts-with has invalid arity"));
            }
            let a = s_arg(&args, 0);
            let b = s_arg(&args, 1);
            Ok(vec![Item::Bool(string_relation(&args, 2, &a, &b, |a, b| a.starts_with(b))?)])
        }
        "ends-with" => {
            if args.len() < 2 || args.len() > 3 {
                return Err(err("XPST0017", "ends-with has invalid arity"));
            }
            let a = s_arg(&args, 0);
            let b = s_arg(&args, 1);
            Ok(vec![Item::Bool(string_relation(&args, 2, &a, &b, |a, b| a.ends_with(b))?)])
        }
        "substring-before" => {
            let a = s_arg(&args, 0);
            let b = s_arg(&args, 1);
            if b.is_empty() {
                Ok(vec![Item::String(String::new())])
            } else {
                Ok(vec![Item::String(a.find(&b).map(|p| a[..p].to_string()).unwrap_or_default())])
            }
        }
        "substring-after" => {
            let a = s_arg(&args, 0);
            let b = s_arg(&args, 1);
            if b.is_empty() {
                Ok(vec![Item::String(a)])
            } else {
                Ok(vec![Item::String(a.find(&b).map(|p| a[p + b.len()..].to_string()).unwrap_or_default())])
            }
        }
        "matches" => {
            let input = s_arg(&args, 0);
            let pattern = s_arg(&args, 1);
            let flags = if args.len() > 2 { s_arg(&args, 2) } else { String::new() };
            if input.is_empty() {
                return Ok(vec![Item::Bool(false)]);
            }
            let re = cached_regex(runtime, &pattern, &flags).map_err(|e| err("FORX0002", e))?;
            Ok(vec![Item::Bool(re.is_match(&input))])
        }
        "replace" => {
            let input = s_arg(&args, 0);
            let pattern = s_arg(&args, 1);
            let replacement = s_arg(&args, 2);
            let flags = if args.len() > 3 { s_arg(&args, 3) } else { String::new() };
            if input.is_empty() {
                return Ok(vec![Item::String(String::new())]);
            }
            let re = cached_regex(runtime, &pattern, &flags).map_err(|e| err("FORX0002", e))?;
            if re.is_match("") {
                return Err(err("FORX0003", "replace pattern matches the zero-length string"));
            }
            Ok(vec![Item::String(re.replace_all(&input, replacement.as_str()).into_owned())])
        }
        "tokenize" => {
            let input = s_arg(&args, 0);
            let pattern = s_arg(&args, 1);
            let flags = if args.len() > 2 { s_arg(&args, 2) } else { String::new() };
            if input.is_empty() {
                return Ok(Vec::new());
            }
            let re = cached_regex(runtime, &pattern, &flags).map_err(|e| err("FORX0002", e))?;
            let parts: Vec<Item> = re.split(&input).map(|s| Item::String(s.to_string())).collect();
            Ok(parts)
        }
        "compare" => {
            let a = args.first().and_then(|s| s.first());
            let b = args.get(1).and_then(|s| s.first());
            match (a, b) {
                (Some(a), Some(b)) => Ok(vec![Item::Int(match compare_items_pub(a, b) {
                    Ordering::Less => -1,
                    Ordering::Equal => 0,
                    Ordering::Greater => 1,
                })]),
                _ => Ok(Vec::new()),
            }
        }
        "codepoint-equal" => {
            let a = first(&args, 0);
            let b = first(&args, 1);
            Ok(vec![Item::Bool(match (a, b) {
                (Some(a), Some(b)) => a.string_value() == b.string_value(),
                _ => false,
            })])
        }
        "encode-for-uri" => Ok(vec![Item::String(encode_uri_component(&s_arg(&args, 0), "-_.~"))]),
        "iri-to-uri" => {
            let s = s_arg(&args, 0);
            let mut out = String::new();
            for ch in s.chars() {
                if ch.is_ascii() && !ch.is_control() && ch != ' ' {
                    out.push(ch);
                } else {
                    let mut buf = [0u8; 4];
                    for b in ch.encode_utf8(&mut buf).as_bytes() {
                        out.push_str(&format!("%{:02X}", b));
                    }
                }
            }
            Ok(vec![Item::String(out)])
        }
        "escape-html-uri" => {
            let s = s_arg(&args, 0);
            let mut out = String::new();
            for ch in s.chars() {
                if (' '..='~').contains(&ch) {
                    out.push(ch);
                } else {
                    let mut buf = [0u8; 4];
                    for b in ch.encode_utf8(&mut buf).as_bytes() {
                        out.push_str(&format!("%{:02X}", b));
                    }
                }
            }
            Ok(vec![Item::String(out)])
        }
        "format-number" => {
            let n = number_arg(&args, 0, f64::NAN);
            let picture = s_arg(&args, 1);
            Ok(vec![Item::String(format_number_picture(n, &picture))])
        }
        "format-integer" => {
            let number = int_arg(&args, 0, 0);
            let picture = s_arg(&args, 1);
            let formatted = format_integer_value(number, &picture).ok_or_else(|| {
                err("FODF1310", format!("invalid format-integer picture `{}`", picture))
            })?;
            Ok(vec![Item::String(formatted)])
        }

        // ---- numbers ----
        "int" => {
            let Some(seq) = args.first() else { return Ok(Vec::new()); };
            if seq.is_empty() {
                return Ok(Vec::new());
            }
            let s = seq[0].string_value();
            match s.trim().parse::<i64>() {
                Ok(i) => Ok(vec![Item::Int(i)]),
                Err(_) => Err(err("FORG0001", format!("cannot cast `{}` to xs:integer", s))),
            }
        }
        "abs" => {
            if args.len() != 1 {
                return Err(err("XPST0017", "abs expects exactly one argument"));
            }
            let v = first(&args, 0).cloned().or_else(|| ctx.context_item().cloned());
            match v {
                Some(Item::Int(i)) => Ok(vec![Item::Int(i.abs())]),
                Some(Item::Float(f)) => Ok(vec![Item::Float(f.abs())]),
                Some(it) if matches!(it.annotation(), Some("xs:float" | "xs:double")) => {
                    let value = it
                        .to_number()
                        .ok_or_else(|| err("XPTY0004", "abs expects a number"))?
                        .abs();
                    Ok(vec![Item::Typed(
                        Box::new(Item::Float(value)),
                        it.annotation().unwrap_or("xs:double").to_string(),
                    )])
                }
                Some(it) if is_decimal(&it) => {
                    let decimal = decimal_from_item(&it)
                        .ok_or_else(|| err("XPTY0004", "abs expects a number"))?;
                    let magnitude = if decimal < 0 { -decimal } else { decimal };
                    Ok(vec![decimal_item(magnitude)])
                }
                Some(_) => Err(err("XPTY0004", "abs expects a number")),
                None => Ok(Vec::new()),
            }
        }
        "ceiling" | "floor" | "round" | "round-half-to-even" => {
            let allows_precision = matches!(local, "round" | "round-half-to-even");
            let legacy_round = local == "round"
                && args.len() == 2
                && runtime
                    .query_version
                    .as_deref()
                    .and_then(|version| version.split('-').next())
                    == Some("1.0");
            if legacy_round {
                return Err(err(
                    "XPST0017",
                    "round with an explicit precision is not available in XQuery 1.0",
                ));
            }
            if args.is_empty() || args.len() > if allows_precision { 2 } else { 1 } {
                return Err(err(
                    "XPST0017",
                    format!("{} has invalid arity", local),
                ));
            }
            let precision = if args.len() == 2 { int_arg(&args, 1, 0) } else { 0 };
            let v = first(&args, 0).cloned().or_else(|| ctx.context_item().cloned());
            let Some(it) = v else { return Ok(Vec::new()); };
            if is_decimal(&it) {
                let decimal = decimal_from_item(&it)
                    .ok_or_else(|| err("XPTY0004", "numeric function expects a number"))?;
                let rounded = match local {
                    "ceiling" => decimal.with_scale_round(precision, bigdecimal::RoundingMode::Ceiling),
                    "floor" => decimal.with_scale_round(precision, bigdecimal::RoundingMode::Floor),
                    "round" => {
                        let mode = if decimal < 0 {
                            bigdecimal::RoundingMode::HalfDown
                        } else {
                            bigdecimal::RoundingMode::HalfUp
                        };
                        decimal.with_scale_round(precision, mode)
                    }
                    _ => decimal.with_scale_round(precision, bigdecimal::RoundingMode::HalfEven),
                };
                return Ok(vec![decimal_item(rounded)]);
            }
            if matches!(it.untyped(), Item::Int(_)) && precision >= 0 {
                return Ok(vec![it]);
            }
            if matches!(it.untyped(), Item::Int(_)) && precision < 0 {
                if let Some(integer) = it.to_i64() {
                    let factor = 10f64.powi((-precision).min(18) as i32);
                    let rounded = ((integer as f64 / factor) + 0.5).floor() * factor;
                    if rounded.is_finite()
                        && rounded >= i64::MIN as f64
                        && rounded <= i64::MAX as f64
                    {
                        return Ok(vec![Item::Int(rounded as i64)]);
                    }
                }
            }
            let f = it.to_number().ok_or_else(|| err("XPTY0004", "numeric function expects a number"))?;
            let factor = 10f64.powi(precision as i32);
            let scaled = f * factor;
            let r = match local {
                "ceiling" => scaled.ceil(),
                "floor" => scaled.floor(),
                "round" => (scaled + 0.5).floor(),
                _ => scaled.round_ties_even(),
            } / factor;
            let r = if r == 0.0 && f.is_sign_negative() { -0.0 } else { r };
            let rounded = Item::Float(r);
            Ok(vec![match it.annotation() {
                Some(annotation @ ("xs:float" | "xs:double")) => {
                    Item::Typed(Box::new(rounded), annotation.to_string())
                }
                _ => rounded,
            }])
        }
        "sum" => {
            let seq = args.first().cloned().unwrap_or_default();
            if seq.is_empty() {
                return Ok(vec![Item::Int(0)]);
            }
            let mut int_sum = 0i64;
            let mut is_float = false;
            let mut float_sum = 0.0f64;
            for it in &seq {
                let (num, _) = numeric_item(it).ok_or_else(|| err("FORG0006", "sum expects numeric values"))?;
                match num {
                    Item::Int(i) if !is_float => int_sum += i,
                    Item::Int(i) => float_sum += i as f64,
                    Item::Float(f) => {
                        float_sum += f;
                        is_float = true;
                    }
                    _ => {}
                }
            }
            Ok(vec![if is_float { Item::Float(float_sum) } else { Item::Int(int_sum) }])
        }
        "avg" => {
            let seq = args.first().cloned().unwrap_or_default();
            if seq.is_empty() {
                return Ok(Vec::new());
            }
            let mut sum = 0f64;
            for it in &seq {
                sum += it.to_number().ok_or_else(|| err("FORG0006", "avg expects numeric values"))?;
            }
            Ok(vec![Item::Float(sum / seq.len() as f64)])
        }
        "min" | "max" => {
            let seq = args.first().cloned().unwrap_or_default();
            let atoms = atomize(&seq).map_err(|e| err("XPTY0004", e))?;
            let mut best: Option<Item> = None;
            for it in atoms {
                match &best {
                    None => best = Some(it),
                    Some(b) => {
                        let ord = compare_items_pub(&it, b);
                        if (local == "min" && ord == Ordering::Less) || (local == "max" && ord == Ordering::Greater) {
                            best = Some(it);
                        }
                    }
                }
            }
            Ok(best.into_iter().collect())
        }

        // ---- sequences ----
        "head" => Ok(args.first().and_then(|s| s.first().cloned()).into_iter().collect()),
        "tail" => {
            let seq = args.first().cloned().unwrap_or_default();
            Ok(seq.into_iter().skip(1).collect())
        }
        "reverse" => {
            let mut seq = args.first().cloned().unwrap_or_default();
            seq.reverse();
            Ok(seq)
        }
        "subsequence" => {
            let seq = args.first().cloned().unwrap_or_default();
            let start = number_arg(&args, 1, 1.0);
            let start_r = start.round();
            let mut out = Vec::new();
            let len = if args.len() > 2 { Some(number_arg(&args, 2, 0.0).round()) } else { None };
            for (i, it) in seq.into_iter().enumerate() {
                let pos = i as f64 + 1.0;
                let ok_start = if start_r.is_nan() { false } else { pos >= start_r };
                let ok_end = match len {
                    Some(l) => pos < start_r + l,
                    None => true,
                };
                if ok_start && ok_end {
                    out.push(it);
                }
            }
            Ok(out)
        }
        "distinct-values" => {
            let seq = args.first().cloned().unwrap_or_default();
            let atoms = atomize(&seq).map_err(|e| err("XPTY0004", e))?;
            let mut out: Vec<Item> = Vec::new();
            for it in atoms {
                if !out.iter().any(|o| compare_items_pub(o, &it) == Ordering::Equal) {
                    out.push(it);
                }
            }
            Ok(out)
        }
        "index-of" => {
            let seq = atomize(&args.first().cloned().unwrap_or_default()).map_err(|e| err("XPTY0004", e))?;
            let needle = first(&args, 1);
            let Some(needle) = needle else { return Ok(Vec::new()); };
            Ok(seq
                .iter()
                .enumerate()
                .filter(|(_, it)| compare_items_pub(it, needle) == Ordering::Equal)
                .map(|(i, _)| Item::Int(i as i64 + 1))
                .collect())
        }
        "insert-before" => {
            let target = args.first().cloned().unwrap_or_default();
            let pos = int_arg(&args, 1, 1).max(1) as usize;
            let inserts = args.get(2).cloned().unwrap_or_default();
            let mut out = Vec::new();
            let idx = (pos - 1).min(target.len());
            out.extend(target[..idx].iter().cloned());
            out.extend(inserts);
            out.extend(target[idx..].iter().cloned());
            Ok(out)
        }
        "remove" => {
            let target = args.first().cloned().unwrap_or_default();
            let pos = int_arg(&args, 1, 0);
            Ok(target
                .into_iter()
                .enumerate()
                .filter(|(i, _)| (*i as i64 + 1) != pos)
                .map(|(_, it)| it)
                .collect())
        }
        "deep-equal" => {
            let a = args.first().cloned().unwrap_or_default();
            let b = args.get(1).cloned().unwrap_or_default();
            Ok(vec![Item::Bool(deep_equal_sequences(&a, &b))])
        }
        "zero-or-one" => {
            let seq = args.first().cloned().unwrap_or_default();
            if seq.len() > 1 {
                return Err(err("FORG0003", "zero-or-one called with a sequence of more than one item"));
            }
            Ok(seq)
        }
        "one-or-more" => {
            let seq = args.first().cloned().unwrap_or_default();
            if seq.is_empty() {
                return Err(err("FORG0004", "one-or-more called with an empty sequence"));
            }
            Ok(seq)
        }
        "exactly-one" => {
            let seq = args.first().cloned().unwrap_or_default();
            if seq.len() != 1 {
                return Err(err("FORG0005", "exactly-one called with a sequence of length != 1"));
            }
            Ok(seq)
        }
        "unordered" => Ok(args.first().cloned().unwrap_or_default()),
        "for-each" => {
            let seq = args.first().cloned().unwrap_or_default();
            let func = args.get(1).cloned().unwrap_or_default();
            let mut out = Vec::new();
            let size = seq.len();
            for (i, it) in seq.into_iter().enumerate() {
                let c = ctx.with_focus(it.clone(), i + 1, size);
                out.extend(callback_call(runtime, &func, vec![vec![it]], &c, "for-each")?);
            }
            Ok(out)
        }
        "filter" => {
            let seq = args.first().cloned().unwrap_or_default();
            let func = args.get(1).cloned().unwrap_or_default();
            let mut out = Vec::new();
            let size = seq.len();
            for (i, it) in seq.into_iter().enumerate() {
                let c = ctx.with_focus(it.clone(), i + 1, size);
                let res = callback_call(runtime, &func, vec![vec![it.clone()]], &c, "filter")?;
                if runtime.effective_boolean(&res)? {
                    out.push(it);
                }
            }
            Ok(out)
        }
        "fold-left" => {
            let seq = args.first().cloned().unwrap_or_default();
            let mut acc = args.get(1).cloned().unwrap_or_default();
            let func = args.get(2).cloned().unwrap_or_default();
            let size = seq.len();
            for (i, it) in seq.into_iter().enumerate() {
                let c = ctx.with_focus(it.clone(), i + 1, size);
                acc = callback_call(runtime, &func, vec![acc, vec![it]], &c, "fold-left")?;
            }
            Ok(acc)
        }
        "fold-right" => {
            let seq = args.first().cloned().unwrap_or_default();
            let mut acc = args.get(1).cloned().unwrap_or_default();
            let func = args.get(2).cloned().unwrap_or_default();
            let size = seq.len();
            for (i, it) in seq.into_iter().enumerate().rev() {
                let c = ctx.with_focus(it.clone(), i + 1, size);
                acc = callback_call(runtime, &func, vec![vec![it], acc], &c, "fold-right")?;
            }
            Ok(acc)
        }
        "for-each-pair" => {
            let a = args.first().cloned().unwrap_or_default();
            let b = args.get(1).cloned().unwrap_or_default();
            let func = args.get(2).cloned().unwrap_or_default();
            let mut out = Vec::new();
            let n = a.len().min(b.len());
            for i in 0..n {
                out.extend(callback_call(
                    runtime,
                    &func,
                    vec![vec![a[i].clone()], vec![b[i].clone()]],
                    ctx,
                    "for-each-pair",
                )?);
            }
            Ok(out)
        }
        "sort" => {
            let seq = args.first().cloned().unwrap_or_default();
            let mut items = seq;
            // Optional collation string and/or key function argument.
            let key_func = args.iter().skip(1).find(|s| matches!(s.first(), Some(Item::Function(_)))).cloned();
            let mut keyed: Vec<(Option<Item>, Item)> = Vec::new();
            for it in items.drain(..) {
                let key = if let Some(f) = &key_func {
                    callback_call(runtime, f, vec![vec![it.clone()]], ctx, "sort")?.into_iter().next()
                } else {
                    Some(it.clone())
                };
                keyed.push((key, it));
            }
            keyed.sort_by(|a, b| match (&a.0, &b.0) {
                (Some(x), Some(y)) => compare_items_pub(x, y),
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
            });
            Ok(keyed.into_iter().map(|(_, it)| it).collect())
        }

        // ---- nodes ----
        "name" => {
            if args.first().map(|s| s.is_empty()).unwrap_or(false) {
                return Ok(vec![Item::String(String::new())]);
            }
            Ok(ctx_size_based(&args, ctx, |it, _, _| {
                if let Item::Node(n) = it {
                    vec![Item::String(n.name())]
                } else {
                    vec![Item::String(String::new())]
                }
            }))
        }
        "local-name" => {
            if args.first().map(|s| s.is_empty()).unwrap_or(false) {
                return Ok(vec![Item::String(String::new())]);
            }
            Ok(ctx_size_based(&args, ctx, |it, _, _| {
                if let Item::Node(n) = it {
                    vec![Item::String(n.local_name())]
                } else {
                    vec![Item::String(String::new())]
                }
            }))
        }
        "namespace-uri" => {
            if args.first().map(|s| s.is_empty()).unwrap_or(false) {
                return Ok(vec![Item::String(String::new())]);
            }
            Ok(ctx_size_based(&args, ctx, |it, _, _| {
                if let Item::Node(n) = it {
                    vec![Item::String(n.namespace().unwrap_or_default())]
                } else {
                    vec![Item::String(String::new())]
                }
            }))
        }
        "node-name" | "resolve-QName" => Ok(ctx_size_based(&args, ctx, |it, _, _| {
            if let Item::Node(n) = it {
                vec![Item::String(n.name())]
            } else {
                Vec::new()
            }
        })),
        "root" => {
            let Some(n) = ctx_node(&args, ctx) else { return Ok(Vec::new()); };
            let mut root = n.root();
            if root.is_document() && root.doc.synthetic {
                let elems: Vec<NodeRef> = root
                    .children()
                    .into_iter()
                    .filter(|c| c.is_element())
                    .collect();
                if elems.len() == 1 {
                    root = elems[0].clone();
                }
            }
            Ok(vec![Item::Node(root)])
        }
        "has-children" => {
            let Some(n) = ctx_node(&args, ctx) else { return Ok(vec![Item::Bool(false)]); };
            Ok(vec![Item::Bool(n.has_children())])
        }
        "base-uri" => {
            let node = ctx_node(&args, ctx);
            match node.as_ref().and_then(|n| n.doc.url.clone()) {
                Some(u) => Ok(vec![Item::String(u)]),
                None => Ok(Vec::new()),
            }
        }
        "static-base-uri" => {
            if let Some(base) = runtime
                .static_base_uri
                .clone()
                .or_else(|| runtime.base_url.clone())
            {
                Ok(vec![Item::String(base)])
            } else {
                Ok(Vec::new())
            }
        }
        "document-uri" => {
            let node = ctx_node(&args, ctx);
            let is_doc = node.as_ref().map(|n| n.is_document()).unwrap_or(false);
            match node.as_ref().and_then(|n| n.doc.url.clone()) {
                Some(u) if is_doc => Ok(vec![Item::String(u)]),
                _ => Ok(Vec::new()),
            }
        }
        "nilled" => Ok(Vec::new()),
        "generate-id" => {
            let Some(n) = ctx_node(&args, ctx) else { return Ok(vec![Item::String(String::new())]); };
            if n.is_attribute() {
                Ok(vec![Item::String(format!("N{:x}a{}", n.doc.seq, n.attr.unwrap_or(0)))])
            } else {
                Ok(vec![Item::String(format!("N{:x}i{}", n.doc.seq, n.id))])
            }
        }
        "path" => {
            let Some(n) = ctx_node(&args, ctx) else { return Ok(Vec::new()); };
            Ok(vec![Item::String(node_path(&n))])
        }
        "lang" => {
            let wanted = s_arg(&args, 0).to_ascii_lowercase();
            let Some(n) = ctx_node(&args, ctx) else { return Ok(vec![Item::Bool(false)]); };
            let mut cur = Some(n);
            while let Some(c) = cur {
                if let Some(v) = c.attr_ci("xml:lang").or_else(|| c.attr_ci("lang")) {
                    let v = v.to_ascii_lowercase();
                    return Ok(vec![Item::Bool(v == wanted || v.starts_with(&format!("{}-", wanted)))]);
                }
                cur = c.parent();
            }
            Ok(vec![Item::Bool(false)])
        }
        "id" => {
            let ids: Vec<String> = args
                .first()
                .map(|s| {
                    s.iter()
                        .flat_map(|i| i.string_value().split_whitespace().map(|x| x.to_string()).collect::<Vec<_>>())
                        .collect()
                })
                .unwrap_or_default();
            let Some(n) = ctx.context_item().and_then(|i| i.as_node()) else { return Ok(Vec::new()); };
            let root = n.root();
            let out: Sequence = root
                .descendants()
                .into_iter()
                .filter(|e| e.is_element() && e.attr_ci("id").map(|v| ids.iter().any(|id| id == v)).unwrap_or(false))
                .map(Item::Node)
                .collect();
            Ok(out)
        }

        // ---- serialization / documents ----
        "serialize" => {
            let seq = args.first().cloned().unwrap_or_default();
            Ok(vec![Item::String(serialize_sequence_xml(&seq))])
        }
        "parse-json" | "json" | "json-doc" => {
            let text = if local == "json-doc" {
                let url = s_arg(&args, 0);
                load_text_resource(runtime, &url)? 
            } else {
                s_arg(&args, 0)
            };
            let text = text.trim();
            if text.starts_with("http://") || text.starts_with("https://") || (local == "json" && !text.starts_with('{') && !text.starts_with('[') && text.contains('/') && args.len() == 1) {
                // Legacy json("url") fallback; string parsing is attempted first
                // below, then resource loading.
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
                    return if local == "json" {
                        Ok(json_value_for_mode(runtime, &v))
                    } else {
                        Ok(json_to_sequence(&v))
                    };
                }
                if local == "json" {
                    let loaded = load_text_resource(runtime, text)?;
                    let v: serde_json::Value = serde_json::from_str(loaded.trim())
                        .map_err(|e| err("FOJS0001", format!("invalid JSON: {}", e)))?;
                    return Ok(json_value_for_mode(runtime, &v));
                }
            }
            let v: serde_json::Value = serde_json::from_str(text)
                .map_err(|e| err("FOJS0001", format!("invalid JSON: {}", e)))?;
            if local == "json" {
                Ok(json_value_for_mode(runtime, &v))
            } else {
                Ok(json_to_sequence(&v))
            }
        }
        "json-to-xml" => json_to_xml_builtin(&args),
        "xml-to-json" => xml_to_json_builtin(&args),
        "parse-xml" | "parse-xml-fragment" => {
            let text = s_arg(&args, 0);
            let doc = crate::dom::parse_xml_document(&text, None, InputFormat::Xml)
                .map_err(|e| err("FODC0006", format!("invalid XML: {}", e)))?;
            Ok(vec![Item::Node(NodeRef::document(doc))])
        }
        "parse-html" => {
            let text = s_arg(&args, 0);
            if text.len() > crate::dom::MAX_XML_INPUT_BYTES {
                return Err(err(
                    "FODC0006",
                    format!(
                        "input exceeds {} bytes",
                        crate::dom::MAX_XML_INPUT_BYTES
                    ),
                ));
            }
            let doc = crate::dom::parse_html_document(&text, None, InputFormat::Html);
            Ok(vec![Item::Node(NodeRef::document(doc))])
        }
        "serialize-json" => {
            let seq = args.first().cloned().unwrap_or_default();
            let v = sequence_to_json(&seq);
            Ok(vec![Item::String(serde_json::to_string(&v).unwrap_or_else(|_| "null".into()))])
        }
        "doc" => {
            let url = s_arg(&args, 0);
            let node = runtime.load_doc_builtin(&url).map_err(|e| err("FODC0002", e))?;
            Ok(vec![Item::Node(node)])
        }
        "doc-available" => {
            let url = s_arg(&args, 0);
            Ok(vec![Item::Bool(runtime.load_doc_builtin(&url).is_ok())])
        }
        "unparsed-text" | "unparsed-text-lines" => {
            let url = s_arg(&args, 0);
            let encoding = if args.len() > 1 { Some(s_arg(&args, 1)) } else { None };
            let text = load_text_resource_enc(runtime, &url, encoding.as_deref())?;
            if local == "unparsed-text-lines" {
                Ok(text.lines().map(|l| Item::String(l.to_string())).collect())
            } else {
                // XPath normalizes CRLF to LF.
                Ok(vec![Item::String(text.replace("\r\n", "\n").replace('\r', "\n"))])
            }
        }
        "unparsed-text-available" => {
            let url = s_arg(&args, 0);
            let encoding = if args.len() > 1 { Some(s_arg(&args, 1)) } else { None };
            Ok(vec![Item::Bool(
                load_text_resource_enc(runtime, &url, encoding.as_deref()).is_ok(),
            )])
        }
        "resolve-uri" => {
            let rel = s_arg(&args, 0);
            let base = if args.len() > 1 {
                s_arg(&args, 1)
            } else {
                runtime
                    .static_base_uri
                    .clone()
                    .or_else(|| runtime.base_url.clone())
                    .unwrap_or_default()
            };
            let resolved = if base.is_empty() {
                rel
            } else {
                Runtime::resolve_url(&rel, Some(&base))
            };
            Ok(vec![Item::String(resolved)])
        }
        "trace" => Ok(args.first().cloned().unwrap_or_default()),
        "error" => {
            let code = if args.is_empty() { "FOER0000".to_string() } else { s_arg(&args, 0) };
            let desc = if args.len() > 1 { s_arg(&args, 1) } else { "error() called".to_string() };
            Err(err(&code, desc))
        }
        "environment-variable" => {
            let name = s_arg(&args, 0);
            Ok(std::env::var(name).map(|v| vec![Item::String(v)]).unwrap_or_default())
        }
        "available-environment-variables" => Ok(std::env::vars()
            .map(|(name, _)| Item::String(name))
            .collect()),
        "default-collation" => Ok(vec![Item::String(
            "http://www.benibela.de/2012/pxp/case-insensitive-clever".to_string(),
        )]),
        "idref" | "element-with-id" => {
            let id = s_arg(&args, 0);
            if id.is_empty() {
                return Ok(Vec::new());
            }
            let root = if args.len() > 1 {
                first(&args, 1).and_then(|item| item.as_node().cloned())
            } else {
                ctx.context_item().and_then(|item| item.as_node().cloned())
            };
            let Some(root) = root else {
                return Ok(Vec::new());
            };
            Ok(root
                .descendants()
                .into_iter()
                .filter(|node| {
                    node.is_element()
                        && (node.attr("xml:id") == Some(id.as_str())
                            || node.attr("id") == Some(id.as_str()))
                })
                .map(Item::Node)
                .collect())
        }
        "function-arity" => {
            let n = first(&args, 0);
            match n {
                Some(Item::Function(f)) => Ok(f.arity.map(|a| vec![Item::Int(a as i64)]).unwrap_or_default()),
                _ => Ok(Vec::new()),
            }
        }
        "function-name" => {
            let n = first(&args, 0);
            match n {
                Some(Item::Function(f)) => Ok(f
                    .name
                    .clone()
                    .map(|n| vec![Item::String(n)])
                    .unwrap_or_default()),
                _ => Ok(Vec::new()),
            }
        }
        "apply" => {
            let func = args.first().cloned().unwrap_or_default();
            let array = array_arg(&args, 1, "apply")?;
            callback_call(runtime, &func, array, ctx, "apply")
        }
        "object" => {
            let flat: Vec<Item> = args.iter().flat_map(|s| s.iter().cloned()).collect();
            let mut props: Vec<(String, Sequence)> = Vec::new();
            let mut i = 0usize;
            while i + 1 < flat.len() {
                let key = flat[i].string_value();
                object_set(&mut props, &key, vec![flat[i + 1].clone()]);
                i += 2;
            }
            Ok(vec![Item::Object(props)])
        }
        "array" => {
            let flat: Vec<Item> = args.iter().flat_map(|s| s.iter().cloned()).collect();
            Ok(vec![Item::Array(flat.into_iter().map(|i| vec![i]).collect())])
        }
        "function-lookup" => {
            let qname = s_arg(&args, 0);
            let arity = int_arg(&args, 1, 0) as usize;
            if runtime.functions.contains_key(&qname) || is_known_builtin(&qname) {
                Ok(vec![Item::Function(std::rc::Rc::new(FunctionValue::named(&qname, arity)))])
            } else {
                Ok(Vec::new())
            }
        }

        // ---- date/time ----
        "current-dateTime" => Ok(vec![Item::String(current_dt_string())]),
        "parse-ietf-date" => {
            let text = s_arg(&args, 0);
            if text.trim().is_empty() {
                return Ok(Vec::new());
            }
            let mut normalized = text.trim().to_string();
            for (name, offset) in [
                ("GMT", "+0000"), ("UTC", "+0000"), ("EST", "-0500"), ("EDT", "-0400"),
                ("CST", "-0600"), ("CDT", "-0500"), ("MST", "-0700"), ("MDT", "-0600"),
                ("PST", "-0800"), ("PDT", "-0700"),
            ] {
                if let Some(prefix) = normalized.strip_suffix(name) {
                    normalized = format!("{} {}", prefix.trim_end(), offset);
                    break;
                }
            }
            let without_weekday = normalized
                .split_once(',')
                .map(|(_, rest)| rest.trim())
                .unwrap_or(normalized.as_str())
                .to_string();
            let parsed = chrono::DateTime::parse_from_rfc2822(&normalized)
                .or_else(|_| chrono::DateTime::parse_from_rfc3339(text.trim()))
                .or_else(|_| {
                    chrono::DateTime::parse_from_str(&without_weekday, "%d %b %Y %H:%M:%S %z")
                })
                .or_else(|_| {
                    chrono::DateTime::parse_from_str(&without_weekday, "%d %b %y %H:%M:%S %z")
                })
                .map_err(|_| err("FORG0001", format!("invalid IETF date `{}`", text)))?;
            Ok(vec![Item::String(
                parsed.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
            )])
        }
        "collation-key" => {
            let input = s_arg(&args, 0);
            let key = base64_encode(input.as_bytes());
            Ok(vec![Item::Typed(
                Box::new(Item::String(key)),
                "xs:base64Binary".to_string(),
            )])
        }
        "current-date" => Ok(vec![Item::String(Local::now().format("%Y-%m-%d%:z").to_string())]),
        "current-time" => Ok(vec![Item::String(Local::now().format("%H:%M:%S%.3f%:z").to_string())]),
        "implicit-timezone" => Ok(vec![Item::String("PT0S".into())]),
        "year-from-dateTime" | "year-from-date" => Ok(extract_dt_part(&s_arg(&args, 0), 0)),
        "month-from-dateTime" | "month-from-date" => Ok(extract_dt_part(&s_arg(&args, 0), 1)),
        "day-from-dateTime" | "day-from-date" => Ok(extract_dt_part(&s_arg(&args, 0), 2)),
        "hours-from-dateTime" | "hours-from-time" => Ok(vec![Item::Int(Local::now().hour() as i64)]),
        "minutes-from-dateTime" | "minutes-from-time" => Ok(vec![Item::Int(Local::now().minute() as i64)]),
        "seconds-from-dateTime" | "seconds-from-time" => Ok(vec![Item::Float(Local::now().second() as f64)]),
        "timezone-from-dateTime" | "timezone-from-date" | "timezone-from-time" => {
            let value = s_arg(&args, 0);
            let offset = if value.ends_with('Z') {
                Some(0i64)
            } else if value.len() >= 6 {
                let tail = &value[value.len() - 6..];
                let bytes = tail.as_bytes();
                if matches!(bytes[0], b'+' | b'-') && bytes[3] == b':' {
                    let hours = tail[1..3].parse::<i64>().ok();
                    let minutes = tail[4..6].parse::<i64>().ok();
                    hours.zip(minutes).map(|(h, m)| {
                        let magnitude = h * 3600 + m * 60;
                        if bytes[0] == b'-' { -magnitude } else { magnitude }
                    })
                } else {
                    None
                }
            } else {
                None
            };
            Ok(offset
                .map(|seconds| {
                    Item::Typed(
                        Box::new(Item::Float(seconds as f64)),
                        "xs:dayTimeDuration".to_string(),
                    )
                })
                .into_iter()
                .collect())
        }
        "string-to-dateTime" | "dateTime" => Ok(vec![Item::String(s_arg(&args, 0))]),
        "format-dateTime" | "format-date" | "format-time" => format_date_function(local, &args),
        "adjust-dateTime-to-timezone" => adjust_datetime_timezone(&args),
        "years-from-duration"
        | "months-from-duration"
        | "days-from-duration"
        | "hours-from-duration"
        | "minutes-from-duration"
        | "seconds-from-duration" => duration_component(local, &args),

        // ---- Xidel / rxidel extensions ----
        "extract" => xidel_extract(&args),
        "css" => {
            let selector = s_arg(&args, 0);
            // The selector is the first argument; the node to search is an
            // optional second argument, otherwise the context item.  Passing
            // the selector string to ctx_node() would never find a node.
            let root = if args.len() > 1 {
                args[1]
                    .first()
                    .and_then(|i| i.as_node().cloned())
                    .or_else(|| ctx.context_item().and_then(|i| i.as_node().cloned()))
            } else {
                ctx.context_item().and_then(|i| i.as_node().cloned())
            };
            let root = root.ok_or_else(|| err("XPTY0004", "css() requires a context node"))?;
            let nodes = css::select(&root, &selector).map_err(|e| err("XPST0003", format!("invalid CSS selector: {}", e)))?;
            Ok(nodes.into_iter().map(Item::Node).collect())
        }
        "eval" => {
            let src = s_arg(&args, 0);
            let expr = crate::xpath::parse_query(&src).map_err(|e| err("XPST0003", e))?;
            runtime.eval_expr(&expr, ctx)
        }
        "inner-html" => Ok(vec![Item::String(ctx_node(&args, ctx).map(|n| n.inner_html()).unwrap_or_default())]),
        "inner-text" => Ok(vec![Item::String(ctx_node(&args, ctx).map(|n| n.string_value()).unwrap_or_default())]),
        "outer-html" => Ok(vec![Item::String(ctx_node(&args, ctx).map(|n| n.outer_html()).unwrap_or_default())]),
        "inner-xml" => Ok(vec![Item::String(ctx_node(&args, ctx).map(|n| n.inner_xml()).unwrap_or_default())]),
        "outer-xml" => Ok(vec![Item::String(ctx_node(&args, ctx).map(|n| n.outer_xml()).unwrap_or_default())]),
        "form" => make_form(runtime, &args, ctx, false),
        "request-combine" => make_form(runtime, &args, ctx, true),
        "get" => {
            let name = s_arg(&args, 0);
            if let Some(v) = ctx.resolve_local(&name) {
                Ok(v.clone())
            } else if let Some(v) = runtime.globals.get(&name) {
                Ok(v.clone())
            } else if args.len() > 1 {
                Ok(args[1].clone())
            } else {
                Ok(Vec::new())
            }
        }
        "read" => {
            let mut line = if let Some(buffer) = runtime.stdin_read_buffer.as_mut() {
                let end = buffer
                    .find('\n')
                    .map(|index| index + 1)
                    .unwrap_or(buffer.len());
                let line = buffer[..end].to_string();
                buffer.drain(..end);
                line
            } else {
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                line
            };
            while line.ends_with('\n') || line.ends_with('\r') {
                line.pop();
            }
            Ok(vec![Item::String(line)])
        }
        "system" => {
            let cmd = s_arg(&args, 0);
            let output = if cfg!(windows) {
                std::process::Command::new("cmd").args(["/C", &cmd]).output()
            } else {
                std::process::Command::new("sh").args(["-c", &cmd]).output()
            };
            match output {
                Ok(o) => Ok(vec![Item::String(String::from_utf8_lossy(&o.stdout).to_string())]),
                Err(e) => Err(err("FOER0000", format!("system() failed: {}", e))),
            }
        }
        "match" => crate::pattern::match_builtin(runtime, &args, ctx),
        "transform" => transform_builtin(runtime, &args, ctx),
        "replace-nodes" => replace_nodes_builtin(runtime, &args, ctx),
        "request-decode" => request_decode_builtin(&args),
        "validate-xsd" => xsd_validate_builtin(runtime, &args),
        "xslt" => xslt_builtin(&args),
        "garbage-collect" => Ok(Vec::new()),
        "request" => x_request(runtime, &args, ctx),
        "argc" => Ok(vec![Item::Int(runtime.config.raw_args.len() as i64)]),
        "argv" => {
            let i = int_arg(&args, 0, 0);
            if i >= 0 && (i as usize) < runtime.config.raw_args.len() {
                Ok(vec![Item::String(runtime.config.raw_args[i as usize].clone())])
            } else {
                Ok(Vec::new())
            }
        }
        "integer" => x_integer(&args),
        "integer-to-base" => x_integer_to_base(&args),
        "call-action" => crate::multipage::x_call_action(runtime, &args, ctx),
        "has-action" => Ok(crate::multipage::x_has_action(runtime, &args)),
        "stop" => Err(err("XPTY0004", "stop() called")),
        "base64Binary" => xs_constructor("base64Binary", &args, runtime.config.print_type_annotations),

        _ => Err(err(
            "XPST0017",
            format!("unknown function `{}`", name),
        )),
    }
}

fn analyze_string(args: &[Sequence]) -> XResult<Sequence> {
    let input = s_arg(args, 0);
    let pattern = s_arg(args, 1);
    let flags = if args.len() > 2 { s_arg(args, 2) } else { String::new() };
    let regex = build_regex(&pattern, &flags).map_err(|e| err("FORX0002", e))?;
    if regex.is_match("") {
        return Err(err("FORX0003", "analyze-string pattern matches the zero-length string"));
    }
    let mut inner = String::new();
    let mut last = 0usize;
    for captures in regex.captures_iter(&input) {
        let Some(whole) = captures.get(0) else { continue; };
        if whole.start() > last {
            inner.push_str("<fn:non-match>");
            inner.push_str(&escape_text(&input[last..whole.start()]));
            inner.push_str("</fn:non-match>");
        }
        inner.push_str("<fn:match>");
        let groups: Vec<(usize, usize, usize)> = captures
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(|(nr, group)| group.map(|g| (g.start(), g.end(), nr)))
            .collect();
        if groups.is_empty() {
            inner.push_str(&escape_text(whole.as_str()));
        } else {
            let mut cursor = whole.start();
            let mut events: Vec<(usize, i32, usize)> = Vec::new();
            for (start, end, nr) in groups {
                events.push((start, 0, nr));
                events.push((end, 1, nr));
            }
            // Open outer (lower group number) first; close inner (higher
            // group number) first when several captures share a boundary.
            events.sort_by_key(|(pos, kind, nr)| (*pos, *kind, if *kind == 0 { *nr } else { usize::MAX - *nr }));
            for (pos, kind, nr) in events {
                if pos > cursor {
                    inner.push_str(&escape_text(&input[cursor..pos]));
                    cursor = pos;
                }
                if kind == 0 {
                    inner.push_str(&format!("<fn:group nr=\"{}\">", nr));
                } else {
                    inner.push_str("</fn:group>");
                }
            }
            if cursor < whole.end() {
                inner.push_str(&escape_text(&input[cursor..whole.end()]));
            }
        }
        inner.push_str("</fn:match>");
        last = whole.end();
    }
    if last < input.len() {
        inner.push_str("<fn:non-match>");
        inner.push_str(&escape_text(&input[last..]));
        inner.push_str("</fn:non-match>");
    }
    let xml = format!(
        "<fn:analyze-string-result xmlns:fn=\"http://www.w3.org/2005/xpath-functions\">{}</fn:analyze-string-result>",
        inner
    );
    let doc = crate::dom::parse_xml_document(&xml, None, InputFormat::Xml)
        .map_err(|e| err("FODC0006", format!("cannot build analyze-string result: {}", e)))?;
    let document = NodeRef::document(doc);
    let root = document
        .children()
        .into_iter()
        .find(|child| child.is_element())
        .unwrap_or(document);
    Ok(vec![Item::Node(root)])
}

fn is_known_builtin(name: &str) -> bool {
    matches!(
        name.rsplit(':').next().unwrap_or(name),
        "count" | "string" | "concat" | "sum" | "true" | "false" | "not" | "empty" | "exists"
            | "name" | "local-name" | "doc" | "parse-json" | "parse-xml" | "serialize" | "sort"
    )
}

/// Xidel functions in the `x:` namespace.  Returns `None` when the local name
/// is a normal builtin that should be handled by the main dispatcher.
fn xidel_prefixed(local: &str, args: &[Sequence], runtime: &mut Runtime, ctx: &EvalCtx) -> XResult<Option<Sequence>> {
    match local {
        "get" | "get-log" | "clear-log" | "argc" | "argv" | "integer" | "integer-to-base" | "request" => {}
        _ => return Ok(None),
    }
    let res = match local {
        "get" => {
            let name = s_arg(args, 0);
            if let Some(v) = ctx.resolve_local(&name) {
                v.clone()
            } else if let Some(v) = runtime.globals.get(&name) {
                v.clone()
            } else if args.len() > 1 {
                args[1].clone()
            } else {
                Vec::new()
            }
        }
        "get-log" => {
            if args.is_empty() || args[0].is_empty() {
                // Log of all assignments as [{name, value}] in log order.
                runtime
                    .log_entries
                    .iter()
                    .map(|(name, v)| {
                        Item::Object(vec![
                            ("name".into(), vec![Item::String(name.clone())]),
                            ("value".into(), v.clone()),
                        ])
                    })
                    .collect()
            } else {
                let name = s_arg(args, 0);
                runtime
                    .log_entries
                    .iter()
                    .filter(|(n, _)| *n == name)
                    .map(|(_, logged)| Item::Array(vec![logged.clone()]))
                    .collect()
            }
        }
        "clear-log" => {
            if args.is_empty() || args[0].is_empty() {
                let names: std::collections::BTreeSet<String> = runtime
                    .history
                    .keys()
                    .chain(runtime.log_entries.iter().map(|(name, _)| name))
                    .chain(runtime.assignment_log.iter().map(|(name, _)| name))
                    .cloned()
                    .collect();
                for name in names {
                    runtime.globals.remove(&name);
                }
                runtime.history.clear();
                runtime.log_entries.clear();
                runtime.assignment_log.clear();
            } else {
                let name = s_arg(args, 0);
                runtime.globals.remove(&name);
                runtime.history.remove(&name);
                runtime.log_entries.retain(|(n, _)| *n != name);
                runtime.assignment_log.retain(|(n, _)| *n != name);
            }
            Vec::new()
        }
        "argc" => vec![Item::Int(runtime.config.raw_args.len() as i64)],
        "argv" => {
            let i = int_arg(args, 0, 0);
            if i >= 0 && (i as usize) < runtime.config.raw_args.len() {
                vec![Item::String(runtime.config.raw_args[i as usize].clone())]
            } else {
                Vec::new()
            }
        }
        "integer" => x_integer(args)?,
        "integer-to-base" => x_integer_to_base(args)?,
        "request" => x_request(runtime, args, ctx)?,
        _ => Vec::new(),
    };
    Ok(Some(res))
}

// ---------------------------------------------------------------------------
// Constructors, math, JSON, maps, arrays
// ---------------------------------------------------------------------------

fn parse_day_time_duration(text: &str) -> Option<f64> {
    let mut rest = text.trim();
    let sign = if let Some(after) = rest.strip_prefix('-') {
        rest = after;
        -1.0
    } else {
        if let Some(after) = rest.strip_prefix('+') {
            rest = after;
        }
        1.0
    };
    let rest = rest.strip_prefix('P')?;
    if rest.is_empty() {
        return None;
    }
    let (date_part, time_part) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    let mut total = 0.0;
    if !date_part.is_empty() {
        let unit = date_part.chars().last()?;
        if unit != 'D' {
            return None;
        }
        let number = &date_part[..date_part.len() - unit.len_utf8()];
        let days = number.parse::<f64>().ok()?;
        if !days.is_finite() || days < 0.0 {
            return None;
        }
        total += days * 86_400.0;
    }
    if let Some(time_part) = time_part {
        if time_part.is_empty() {
            return None;
        }
        let mut rest = time_part;
        let mut last_scale = f64::INFINITY;
        while !rest.is_empty() {
            let number_end = rest
                .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
                .unwrap_or(rest.len());
            if number_end == 0 || number_end >= rest.len() {
                return None;
            }
            let number = rest[..number_end].parse::<f64>().ok()?;
            let unit = rest[number_end..].chars().next()?;
            let scale = match unit {
                'H' => 3_600.0,
                'M' => 60.0,
                'S' => 1.0,
                _ => return None,
            };
            if scale >= last_scale || !number.is_finite() || number < 0.0 {
                return None;
            }
            total += number * scale;
            last_scale = scale;
            rest = &rest[number_end + unit.len_utf8()..];
        }
    }
    Some(sign * total)
}

fn format_date_function(local: &str, args: &[Sequence]) -> XResult<Sequence> {
    let input = s_arg(args, 0);
    let picture = s_arg(args, 1);
    let (value, offset): (chrono::NaiveDateTime, Option<chrono::FixedOffset>) = if local == "format-time" {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&format!("1970-01-01T{}", input)) {
            (dt.naive_local(), Some(*dt.offset()))
        } else {
            let time = chrono::NaiveTime::parse_from_str(&input, "%H:%M:%S%.f").ok();
            let Some(time) = time else {
                return Err(err("FORG0001", format!("invalid time value `{}`", input)));
            };
            (chrono::NaiveDate::from_ymd_opt(1970, 1, 1).unwrap().and_time(time), None)
        }
    } else if local == "format-date" {
        let date_part = input.get(..10).unwrap_or(&input);
        let zone_part = input.get(10..).unwrap_or("");
        let date = chrono::NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok();
        let Some(date) = date else {
            return Err(err("FORG0001", format!("invalid date value `{}`", input)));
        };
        let offset = if zone_part.is_empty() {
            None
        } else {
            chrono::DateTime::parse_from_str(
                &format!("{}T00:00:00{}", date, zone_part),
                "%Y-%m-%dT%H:%M:%S%:z",
            )
            .ok()
            .map(|dt| *dt.offset())
        };
        (date.and_hms_opt(0, 0, 0).unwrap(), offset)
    } else if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&input) {
        (dt.naive_local(), Some(*dt.offset()))
    } else {
        let parsed = chrono::NaiveDateTime::parse_from_str(&input, "%Y-%m-%dT%H:%M:%S%.f").ok();
        let Some(parsed) = parsed else {
            return Err(err("FORG0001", format!("invalid date/time value `{}`", input)));
        };
        (parsed, None)
    };
    use chrono::{Datelike, Timelike};
    let mut out = String::new();
    let mut rest = picture.as_str();
    while let Some(start) = rest.find('[') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find(']') else {
            out.push('[');
            rest = after;
            continue;
        };
        let token = &after[..end];
        rest = &after[end + 1..];
        let mut chars = token.chars();
        let Some(component) = chars.next() else {
            out.push_str(token);
            continue;
        };
        let spec: String = chars.collect();
        let digits = spec.chars().take_while(|c| c.is_ascii_digit()).count();
        let width = if spec.starts_with('0') {
            digits.max(1)
        } else {
            spec[..digits].parse::<usize>().ok().filter(|w| *w > 0).unwrap_or(1)
        };
        let modifier = &spec[digits..];
        let name_style = if modifier.contains('N') && modifier.contains('n') {
            Some("title")
        } else if modifier.starts_with('N') {
            Some("upper")
        } else if modifier.starts_with('n') {
            Some("lower")
        } else {
            None
        };
        let month_names = [
            "january", "february", "march", "april", "may", "june", "july",
            "august", "september", "october", "november", "december",
        ];
        let weekday_names = [
            "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday",
        ];
        let styled_name = |name: &str, style: Option<&str>| match style {
            Some("upper") => name.to_ascii_uppercase(),
            Some("title") => {
                let mut chars = name.chars();
                chars.next().map(|c| c.to_ascii_uppercase()).into_iter().chain(chars).collect()
            }
            _ => name.to_string(),
        };
        if component == 'Z' || component == 'z' {
            if let Some(offset) = offset {
                let total_minutes = offset.local_minus_utc() / 60;
                let sign = if total_minutes >= 0 { '+' } else { '-' };
                let minutes = total_minutes.abs();
                let zone = if component == 'Z' {
                    format!("{}{:02}:{:02}", sign, minutes / 60, minutes % 60)
                } else {
                    format!("GMT{}{:02}:{:02}", sign, minutes / 60, minutes % 60)
                };
                out.push_str(&zone);
            }
            continue;
        }
        if component == 'F' {
            let name = weekday_names[value.weekday().num_days_from_monday() as usize];
            out.push_str(&styled_name(name, name_style.or(Some("lower"))));
            continue;
        }
        if component == 'M' && name_style.is_some() {
            let name = month_names[(value.month() - 1) as usize];
            out.push_str(&styled_name(name, name_style));
            continue;
        }
        if component == 'P' {
            let text = if value.hour() < 12 { "am" } else { "pm" };
            out.push_str(&if modifier.starts_with('N') {
                text.to_ascii_uppercase()
            } else {
                text.to_string()
            });
            continue;
        }
        if component == 'f' {
            let frac = format!("{:09}", value.nanosecond());
            out.push_str(&frac[..width.min(9)]);
            continue;
        }
        let numeric = match component {
            'Y' => Some(value.year() as i64),
            'M' => Some(value.month() as i64),
            'D' => Some(value.day() as i64),
            'd' => Some(value.ordinal() as i64),
            'W' => Some(value.iso_week().week() as i64),
            'H' => Some(value.hour() as i64),
            'm' => Some(value.minute() as i64),
            's' => Some(value.second() as i64),
            'h' => Some(match value.hour() % 12 { 0 => 12, h => h as i64 }),
            _ => None,
        };
        if let Some(number) = numeric {
            if modifier.starts_with('o') {
                out.push_str(&ordinal_number(number));
            } else if modifier.starts_with('w') || modifier.starts_with('W') {
                out.push_str(&format_integer_value(number, &format!("w{}", modifier.get(1..).unwrap_or(""))).unwrap_or_else(|| number.to_string()));
            } else {
            out.push_str(&format!("{:0width$}", number, width = width));
            }
        } else {
            out.push('[');
            out.push_str(token);
            out.push(']');
        }
    }
    out.push_str(rest);
    Ok(vec![Item::String(out)])
}

fn ordinal_number(number: i64) -> String {
    let suffix = if (11..=13).contains(&(number % 100).abs()) {
        "th"
    } else {
        match (number % 10).abs() {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{}{}", number, suffix)
}

fn roman_number(mut number: i64, upper: bool) -> Option<String> {
    if !(1..=3999).contains(&number) {
        return None;
    }
    let table = [
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"),
        (100, "C"), (90, "XC"), (50, "L"), (40, "XL"),
        (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
    ];
    let mut out = String::new();
    for (value, symbol) in table {
        while number >= value {
            out.push_str(symbol);
            number -= value;
        }
    }
    Some(if upper { out } else { out.to_ascii_lowercase() })
}

fn alphabetic_number(mut number: i64, upper: bool) -> Option<String> {
    if number <= 0 {
        return None;
    }
    let mut chars = Vec::new();
    while number > 0 {
        number -= 1;
        chars.push((b'a' + (number % 26) as u8) as char);
        number /= 26;
    }
    chars.reverse();
    let out: String = chars.into_iter().collect();
    Some(if upper { out.to_ascii_uppercase() } else { out })
}

fn number_words(number: u64) -> String {
    const ONES: [&str; 20] = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
        "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen",
        "seventeen", "eighteen", "nineteen",
    ];
    const TENS: [&str; 10] = [
        "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    fn below_thousand(n: u64) -> String {
        if n < 20 {
            return ONES[n as usize].to_string();
        }
        if n < 100 {
            let tens = TENS[(n / 10) as usize];
            return if n.is_multiple_of(10) { tens.to_string() } else { format!("{}-{}", tens, ONES[(n % 10) as usize]) };
        }
        let rest = n % 100;
        let head = format!("{} hundred", ONES[(n / 100) as usize]);
        if rest == 0 { head } else { format!("{} {}", head, below_thousand(rest)) }
    }
    if number == 0 {
        return "zero".to_string();
    }
    let scales = [(1_000_000_000_000u64, "trillion"), (1_000_000_000, "billion"), (1_000_000, "million"), (1_000, "thousand")];
    let mut parts = Vec::new();
    let mut rest = number;
    for (scale, name) in scales {
        if rest >= scale {
            parts.push(format!("{} {}", below_thousand(rest / scale), name));
            rest %= scale;
        }
    }
    if rest > 0 {
        parts.push(below_thousand(rest));
    }
    parts.join(" ")
}

fn ordinal_words(words: &str) -> String {
    let suffixes = [
        ("one", "first"), ("two", "second"), ("three", "third"), ("five", "fifth"),
        ("eight", "eighth"), ("nine", "ninth"), ("twelve", "twelfth"),
    ];
    for (cardinal, ordinal) in suffixes {
        if let Some(prefix) = words.strip_suffix(cardinal) {
            return format!("{}{}", prefix, ordinal);
        }
    }
    if let Some(prefix) = words.strip_suffix('y') {
        return format!("{}ieth", prefix);
    }
    format!("{}th", words)
}

fn format_integer_value(number: i64, picture: &str) -> Option<String> {
    let (primary, modifier) = picture.split_once(';').unwrap_or((picture, ""));
    let negative = number < 0;
    let magnitude = number.unsigned_abs();
    let mut out = match primary {
        "I" => roman_number(number, true)?,
        "i" => roman_number(number, false)?,
        "A" => alphabetic_number(number, true)?,
        "a" => alphabetic_number(number, false)?,
        "w" | "W" => {
            let words = number_words(magnitude);
            let words = if modifier.starts_with('o') { ordinal_words(&words) } else { words };
            if negative { format!("minus {}", words) } else { words }
        }
        _ => {
            let min_width = primary.chars().filter(|c| *c == '0' || *c == '1').count().max(1);
            let grouped = primary.contains(',');
            let digits = format!("{:0width$}", magnitude, width = min_width);
            let group_size = if grouped {
                primary.rsplit(',').next().unwrap_or(primary).len().max(1)
            } else {
                0
            };
            let mut formatted = String::new();
            for (i, ch) in digits.chars().enumerate() {
                if group_size > 0 && i > 0 && (digits.len() - i) % group_size == 0 {
                    formatted.push(',');
                }
                formatted.push(ch);
            }
            if negative { format!("-{}", formatted) } else { formatted }
        }
    };
    if modifier.starts_with('o') && primary.chars().all(|c| c.is_ascii_digit()) {
        out = ordinal_number(number);
    }
    Some(out)
}

fn adjust_datetime_timezone(args: &[Sequence]) -> XResult<Sequence> {
    let input = s_arg(args, 0);
    let naive = chrono::NaiveDateTime::parse_from_str(&input, "%Y-%m-%dT%H:%M:%S%.f").ok()
        .or_else(|| chrono::DateTime::parse_from_rfc3339(&input).ok().map(|dt| dt.naive_local()));
    let Some(naive) = naive else {
        return Err(err("FORG0001", format!("invalid dateTime value `{}`", input)));
    };
    let seconds = first(args, 1).and_then(|item| item.to_number()).unwrap_or(0.0) as i32;
    let offset = chrono::FixedOffset::east_opt(seconds)
        .ok_or_else(|| err("FODT0003", "invalid timezone offset"))?;
    let adjusted = naive.and_local_timezone(offset).single()
        .ok_or_else(|| err("FODT0001", "cannot apply timezone"))?;
    Ok(vec![Item::String(
        adjusted.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
    )])
}

fn duration_component(local: &str, args: &[Sequence]) -> XResult<Sequence> {
    let input = s_arg(args, 0);
    if input.is_empty() {
        return Ok(Vec::new());
    }
    let text = input.trim();
    let sign = if text.starts_with('-') { -1.0 } else { 1.0 };
    let body = text.trim_start_matches(['-', '+']);
    let annotation = first(args, 0).and_then(|item| item.annotation()).unwrap_or("");
    let is_day_time = annotation == "xs:dayTimeDuration"
        || (annotation != "xs:yearMonthDuration"
            && (body.contains('D') || body.contains('T'))
            && !body.contains('Y'));
    if is_day_time {
        // dayTimeDuration (or a lexical value yielding only day/time fields).
        let seconds = parse_day_time_duration(text)
            .ok_or_else(|| err("FORG0001", format!("invalid duration `{}`", input)))?;
        let total = seconds.abs();
        let result = match local {
            "days-from-duration" => (total / 86_400.0).floor(),
            "hours-from-duration" => ((total % 86_400.0) / 3_600.0).floor(),
            "minutes-from-duration" => ((total % 3_600.0) / 60.0).floor(),
            "seconds-from-duration" => total % 60.0,
            _ => 0.0,
        };
        return Ok(vec![if local == "seconds-from-duration" {
            Item::Float(sign * result)
        } else {
            Item::Int((sign * result) as i64)
        }]);
    }
    // yearMonthDuration lexical form.
    let rest = body.strip_prefix('P').unwrap_or(body);
    let mut years = 0i64;
    let mut months = 0i64;
    let mut number = String::new();
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            number.push(ch);
        } else {
            let value = number.parse::<i64>().unwrap_or(0);
            number.clear();
            if ch == 'Y' {
                years = value;
            } else if ch == 'M' {
                months = value;
            }
        }
    }
    let total_months = (years * 12 + months) * sign as i64;
    let value = match local {
        "years-from-duration" => total_months / 12,
        "months-from-duration" => total_months % 12,
        _ => 0,
    };
    Ok(vec![Item::Int(value)])
}

fn xs_constructor(local: &str, args: &[Sequence], annotate: bool) -> XResult<Sequence> {
    if args.is_empty() {
        // xs:dateTime() with no args is not standard, but permit empty.
        return Ok(Vec::new());
    }
    let seq = &args[0];
    if seq.is_empty() {
        return Ok(Vec::new());
    }
    if seq.len() > 1 {
        return Err(err("XPTY0004", format!("xs:{} expects a single value", local)));
    }
    let item = &seq[0];
    let result = match local {
        "string" | "untypedAtomic" | "normalizedString" | "token" | "anyURI" | "QName" => {
            Item::String(item.string_value())
        }
        "integer" | "int" | "long" | "short" | "byte" | "nonNegativeInteger"
        | "positiveInteger" | "negativeInteger" | "nonPositiveInteger"
        | "unsignedLong" | "unsignedInt" | "unsignedShort" | "unsignedByte" => {
            let value = item.to_i64().ok_or_else(|| {
                err("FORG0001", format!("cannot cast `{}` to xs:{}", item.string_value(), local))
            })?;
            let in_range = match local {
                "short" => (-32_768..=32_767).contains(&value),
                "byte" => (-128..=127).contains(&value),
                "nonNegativeInteger" | "unsignedLong" | "unsignedInt" | "unsignedShort" | "unsignedByte" => value >= 0,
                "positiveInteger" => value > 0,
                "negativeInteger" => value < 0,
                "nonPositiveInteger" => value <= 0,
                _ => true,
            } && (local != "unsignedInt" || value <= 4_294_967_295)
                && (local != "unsignedShort" || value <= 65_535)
                && (local != "unsignedByte" || value <= 255);
            if !in_range {
                return Err(err("FORG0001", format!("value `{}` is out of range for xs:{}", value, local)));
            }
            Item::Int(value)
        }
        "decimal" => {
            let canonical = crate::value::decimal_from_lexical(&item.string_value())
                .map(|value| value.string_value())
                .ok_or_else(|| err("FORG0001", format!("cannot cast `{}` to xs:decimal", item.string_value())))?;
            Item::String(canonical)
        }
        "double" | "float" => {
            Item::Float(item.to_number().ok_or_else(|| err("FORG0001", format!("cannot cast `{}` to xs:{}", item.string_value(), local)))?)
        }
        "boolean" => {
            let s = item.string_value();
            match item {
                Item::Bool(_) => item.clone(),
                _ if s.trim() == "true" || s.trim() == "1" => Item::Bool(true),
                _ if s.trim() == "false" || s.trim() == "0" => Item::Bool(false),
                _ if matches!(item, Item::Int(_) | Item::Float(_)) => Item::Bool(item.to_number().unwrap_or(0.0) != 0.0),
                _ => return Err(err("FORG0001", format!("cannot cast `{}` to xs:boolean", s))),
            }
        }
        "base64Binary" => {
            let s = item.string_value();
            Item::String(base64_decode(&s).map(|b| base64_encode(&b)).unwrap_or(s))
        }
        "dayTimeDuration" => {
            let s = item.string_value();
            Item::Float(parse_day_time_duration(&s).ok_or_else(|| {
                err(
                    "FORG0001",
                    format!("cannot cast `{}` to xs:dayTimeDuration", s),
                )
            })?)
        }
        _ => Item::String(item.string_value()),
    };
    let typed_for_arithmetic = matches!(
        local,
        "decimal" | "double" | "float" | "date" | "dateTime" | "time" | "yearMonthDuration"
        | "dayTimeDuration" | "duration" | "QName" | "base64Binary" | "hexBinary"
    );
    if annotate || typed_for_arithmetic {
        Ok(vec![Item::Typed(Box::new(result), format!("xs:{}", local))])
    } else {
        Ok(vec![result])
    }
}

fn math_function(local: &str, args: &[Sequence]) -> XResult<Sequence> {
    let n = number_arg(args, 0, f64::NAN);
    let x = match local {
        "pi" => std::f64::consts::PI,
        "e" => std::f64::consts::E,
        "sqrt" => n.sqrt(),
        "sin" => n.sin(),
        "cos" => n.cos(),
        "tan" => n.tan(),
        "asin" => n.asin(),
        "acos" => n.acos(),
        "atan" => n.atan(),
        "atan2" => n.atan2(number_arg(args, 1, 0.0)),
        "exp" => n.exp(),
        "exp10" => 10f64.powf(n),
        "log" => n.ln(),
        "log10" => n.log10(),
        "pow" => n.powf(number_arg(args, 1, 1.0)),
        "abs" => n.abs(),
        "floor" => n.floor(),
        "ceiling" => n.ceil(),
        "round" => n.round(),
        "round-half-to-even" => n.round_ties_even(),
        _ => return Err(err("XPST0017", format!("unknown math function math:{}", local))),
    };
    Ok(vec![Item::Float(x)])
}

fn json_members_owned(args: Vec<Sequence>) -> Sequence {
    let mut out = Vec::new();
    let Some(mut sequence) = args.into_iter().next() else {
        return out;
    };
    if sequence.is_empty() {
        return out;
    }
    match sequence.swap_remove(0) {
        Item::Object(props) => {
            for (_, value) in props {
                out.extend(value);
            }
        }
        Item::Array(members) => {
            for member in members {
                out.extend(member);
            }
        }
        other => out.push(other),
    }
    out
}

fn json_function(local: &str, args: &[Sequence], runtime: &mut Runtime, ctx: &EvalCtx) -> XResult<Sequence> {
    match local {
        "null" => Ok(vec![Item::Null]),
        "is-null" => {
            let seq = args.first().cloned().unwrap_or_default();
            Ok(vec![Item::Bool(seq.len() == 1 && matches!(seq[0], Item::Null))])
        }
        "keys" => {
            let mut out = Vec::new();
            if let Some(Item::Object(props)) = first(args, 0) {
                for (k, _) in props {
                    out.push(Item::String(k.clone()));
                }
            } else if let Some(Item::Array(members)) = first(args, 0) {
                for i in 1..=members.len() {
                    out.push(Item::Int(i as i64));
                }
            }
            Ok(out)
        }
        "members" | "values" => {
            Ok(json_members_owned(vec![args.first().cloned().unwrap_or_default()]))
        }
        "size" => {
            let n = match first(args, 0) {
                Some(Item::Object(props)) => props.len(),
                Some(Item::Array(members)) => members.len(),
                Some(Item::String(s)) => s.chars().count(),
                _ => 0,
            };
            Ok(vec![Item::Int(n as i64)])
        }
        "type" => {
            let t = match first(args, 0) {
                Some(Item::Object(_)) => "object",
                Some(Item::Array(_)) => "array",
                Some(Item::String(_)) => "string",
                Some(Item::Bool(_)) => "boolean",
                Some(Item::Int(_) | Item::Float(_)) => "number",
                Some(Item::Null) => "null",
                Some(Item::Node(_)) => "node",
                _ => "undefined",
            };
            Ok(vec![Item::String(t.into())])
        }
        "parse-json" | "json-doc" => {
            let text = if local == "json-doc" {
                let url = s_arg(args, 0);
                load_text_resource(runtime, &url)?
            } else {
                s_arg(args, 0)
            };
            let v: serde_json::Value = serde_json::from_str(text.trim())
                .map_err(|e| err("FOJS0001", format!("invalid JSON: {}", e)))?;
            // jn:parse-json always uses the JSONiq null-item model (legacy).
            Ok(vec![json_to_item(&v)])
        }
        "encode-for-uri" => Ok(vec![Item::String(encode_uri_component(&s_arg(args, 0), "-_.~"))]),
        "serialize" => {
            let v = sequence_to_json(&args.first().cloned().unwrap_or_default());
            Ok(vec![Item::String(serde_json::to_string(&v).unwrap_or_else(|_| "null".into()))])
        }
        _ => {
            let _ = ctx;
            Err(err("XPST0017", format!("unknown JSONiq function jn:{}", local)))
        }
    }
}

fn map_function(local: &str, args: &[Sequence], runtime: &mut Runtime, ctx: &EvalCtx) -> XResult<Sequence> {
    match local {
        "get" => {
            let map = singleton_map(args, 0, "map:get")?;
            let key = first(args, 1).map(key_string_from_item).unwrap_or_default();
            Ok(match object_get(&map, &key) {
                Some(v) => v.clone(),
                None => match object_get_ci(&map, &key) {
                    Some(v) => v.clone(),
                    None => Vec::new(),
                },
            })
        }
        "contains" => {
            let map = singleton_map(args, 0, "map:contains")?;
            let key = first(args, 1).map(key_string_from_item).unwrap_or_default();
            Ok(vec![Item::Bool(object_get(&map, &key).is_some())])
        }
        "keys" => {
            let map = singleton_map(args, 0, "map:keys")?;
            Ok(map.into_iter().map(|(k, _)| Item::String(k)).collect())
        }
        "size" => Ok(vec![Item::Int(singleton_map(args, 0, "map:size")?.len() as i64)]),
        "put" => {
            let mut map = singleton_map(args, 0, "map:put")?;
            let key = first(args, 1).map(key_string_from_item).unwrap_or_default();
            let val = args.get(2).cloned().unwrap_or_default();
            object_set(&mut map, &key, val);
            Ok(vec![Item::Object(map)])
        }
        "remove" => {
            let mut map = singleton_map(args, 0, "map:remove")?;
            for it in args.get(1).map(|s| s.as_slice()).unwrap_or(&[]) {
                object_remove(&mut map, &key_string_from_item(it));
            }
            Ok(vec![Item::Object(map)])
        }
        "entry" => {
            let key = first(args, 0).map(key_string_from_item).unwrap_or_default();
            let val = args.get(1).cloned().unwrap_or_default();
            Ok(vec![Item::Object(vec![(key, val)])])
        }
        "merge" => {
            let mut out: Vec<(String, Sequence)> = Vec::new();
            let seq = args.first().cloned().unwrap_or_default();
            let mut duplicates = "use-first".to_string();
            if let Some(Item::Object(opts)) = first(args, 1) {
                if let Some(v) = object_get(opts, "duplicates") {
                    duplicates = v.first().map(|i| i.string_value()).unwrap_or_default();
                }
            }
            for it in &seq {
                if let Item::Object(props) = it {
                    for (k, v) in props {
                        if let Some((_, existing)) = out.iter_mut().find(|(ek, _)| ek == k) {
                            match duplicates.as_str() {
                                "use-last" => *existing = v.clone(),
                                "combine" => existing.extend(v.clone()),
                                "reject" => return Err(err("FOJS0003", format!("duplicate key `{}`", k))),
                                _ => {}
                            }
                        } else {
                            out.push((k.clone(), v.clone()));
                        }
                    }
                }
            }
            Ok(vec![Item::Object(out)])
        }
        "find" => {
            let map = singleton_map(args, 0, "map:find")?;
            let key = first(args, 1).map(key_string_from_item).unwrap_or_default();
            fn find_in_item(item: &Item, key: &str, out: &mut Vec<Sequence>) {
                match item {
                    Item::Object(props) => {
                        for (k, value) in props {
                            if k == key {
                                out.push(value.clone());
                            }
                            for child in value {
                                find_in_item(child, key, out);
                            }
                        }
                    }
                    Item::Array(members) => {
                        for member in members {
                            for child in member {
                                find_in_item(child, key, out);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let mut found = Vec::new();
            for (k, value) in &map {
                if k == &key {
                    found.push(value.clone());
                }
                for child in value {
                    find_in_item(child, &key, &mut found);
                }
            }
            Ok(vec![Item::Array(found)])
        }
        "for-each" => {
            let map = singleton_map(args, 0, "map:for-each")?;
            let func = args.get(1).cloned().unwrap_or_default();
            let mut out = Vec::new();
            for (k, v) in map {
                out.extend(callback_call(
                    runtime,
                    &func,
                    vec![vec![Item::String(k)], v],
                    ctx,
                    "map:for-each",
                )?);
            }
            Ok(out)
        }
        "entries" => {
            let map = singleton_map(args, 0, "map:entries")?;
            Ok(map
                .into_iter()
                .map(|(key, value)| Item::Object(vec![(key, value)]))
                .collect())
        }
        "filter" => {
            let map = singleton_map(args, 0, "map:filter")?;
            let func = args.get(1).cloned().unwrap_or_default();
            let mut out = Vec::new();
            for (key, value) in map {
                let keep = callback_call(
                    runtime,
                    &func,
                    vec![vec![Item::String(key.clone())], value.clone()],
                    ctx,
                    "map:filter",
                )?;
                if runtime.effective_boolean(&keep)? {
                    out.push((key, value));
                }
            }
            Ok(vec![Item::Object(out)])
        }
        _ => Err(err("XPST0017", format!("unknown map function map:{}", local))),
    }
}

fn array_function(local: &str, args: &[Sequence], runtime: &mut Runtime, ctx: &EvalCtx) -> XResult<Sequence> {
    match local {
        "size" => Ok(vec![Item::Int(array_arg(args, 0, "array:size")?.len() as i64)]),
        "get" => {
            let arr = array_arg(args, 0, "array:get")?;
            let i = int_arg(args, 1, 0);
            if i >= 1 && (i as usize) <= arr.len() {
                Ok(arr[i as usize - 1].clone())
            } else {
                Err(err("FOAY0001", "array index out of bounds"))
            }
        }
        "put" => {
            let mut arr = array_arg(args, 0, "array:put")?;
            let i = int_arg(args, 1, 0);
            if i < 1 || (i as usize) > arr.len() {
                return Err(err("FOAY0001", "array index out of bounds"));
            }
            arr[i as usize - 1] = args.get(2).cloned().unwrap_or_default();
            Ok(vec![Item::Array(arr)])
        }
        "append" => {
            let mut arr = array_arg(args, 0, "array:append")?;
            arr.push(args.get(1).cloned().unwrap_or_default());
            Ok(vec![Item::Array(arr)])
        }
        "join" => {
            let mut out = Vec::new();
            for it in args.first().map(|s| s.as_slice()).unwrap_or(&[]) {
                if let Item::Array(m) = it {
                    out.extend(m.clone());
                }
            }
            Ok(vec![Item::Array(out)])
        }
        "subarray" => {
            let arr = array_arg(args, 0, "array:subarray")?;
            let start = int_arg(args, 1, 1);
            if start < 1 || (start as usize) > arr.len() + 1 {
                return Err(err("FOAY0001", "array:subarray start out of bounds"));
            }
            let mut end = arr.len();
            if args.len() > 2 {
                let len = int_arg(args, 2, 0);
                if len < 0 {
                    return Err(err("FOAY0002", "negative array:subarray length"));
                }
                end = ((start - 1) as usize + len as usize).min(arr.len());
            }
            Ok(vec![Item::Array(arr[(start - 1) as usize..end].to_vec())])
        }
        "remove" => {
            let mut arr = array_arg(args, 0, "array:remove")?;
            let positions: Vec<i64> = args
                .get(1)
                .map(|s| s.iter().filter_map(|i| i.to_i64()).collect())
                .unwrap_or_default();
            for p in positions.into_iter().rev() {
                if p < 1 || (p as usize) > arr.len() {
                    return Err(err("FOAY0001", "array:remove position out of bounds"));
                }
                arr.remove(p as usize - 1);
            }
            Ok(vec![Item::Array(arr)])
        }
        "insert-before" => {
            let mut arr = array_arg(args, 0, "array:insert-before")?;
            let pos = int_arg(args, 1, 1);
            if pos < 1 || (pos as usize) > arr.len() + 1 {
                return Err(err("FOAY0001", "array:insert-before position out of bounds"));
            }
            arr.insert(pos as usize - 1, args.get(2).cloned().unwrap_or_default());
            Ok(vec![Item::Array(arr)])
        }
        "head" => Ok(array_arg(args, 0, "array:head")?.first().cloned().unwrap_or_default()),
        "tail" => {
            let arr = array_arg(args, 0, "array:tail")?;
            Ok(vec![Item::Array(arr.into_iter().skip(1).collect())])
        }
        "reverse" => {
            let mut arr = array_arg(args, 0, "array:reverse")?;
            arr.reverse();
            Ok(vec![Item::Array(arr)])
        }
        "flatten" => {
            fn flatten_item(it: &Item, out: &mut Vec<Item>) {
                match it {
                    Item::Array(members) => {
                        for m in members {
                            for x in m {
                                flatten_item(x, out);
                            }
                        }
                    }
                    other => out.push(other.clone()),
                }
            }
            let mut out = Vec::new();
            for it in args.first().map(|s| s.as_slice()).unwrap_or(&[]) {
                flatten_item(it, &mut out);
            }
            Ok(out)
        }
        "for-each" => {
            let arr = array_arg(args, 0, "array:for-each")?;
            let func = args.get(1).cloned().unwrap_or_default();
            let mut out = Vec::new();
            for member in arr {
                let res = callback_call(runtime, &func, vec![member], ctx, "array:for-each")?;
                out.extend(res);
            }
            Ok(vec![Item::Array(out.into_iter().map(|i| vec![i]).collect())])
        }
        "for-each-pair" => {
            let left = array_arg(args, 0, "array:for-each-pair")?;
            let right = array_arg(args, 1, "array:for-each-pair")?;
            let func = args.get(2).cloned().unwrap_or_default();
            let mut out = Vec::new();
            for (a, b) in left.into_iter().zip(right) {
                let result = callback_call(runtime, &func, vec![a, b], ctx, "array:for-each-pair")?;
                out.push(result);
            }
            Ok(vec![Item::Array(out)])
        }
        "index-where" => {
            let arr = array_arg(args, 0, "array:index-where")?;
            let func = args.get(1).cloned().unwrap_or_default();
            let mut out = Vec::new();
            for (index, member) in arr.into_iter().enumerate() {
                let selected = callback_call(runtime, &func, vec![member], ctx, "array:index-where")?;
                if runtime.effective_boolean(&selected)? {
                    out.push(Item::Int(index as i64 + 1));
                }
            }
            Ok(out)
        }
        "filter" => {
            let arr = array_arg(args, 0, "array:filter")?;
            let func = args.get(1).cloned().unwrap_or_default();
            let mut out = Vec::new();
            for member in arr {
                let res = callback_call(runtime, &func, vec![member.clone()], ctx, "array:filter")?;
                if runtime.effective_boolean(&res)? {
                    out.push(member);
                }
            }
            Ok(vec![Item::Array(out)])
        }
        "fold-left" => {
            let arr = array_arg(args, 0, "array:fold-left")?;
            let mut acc = args.get(1).cloned().unwrap_or_default();
            let func = args.get(2).cloned().unwrap_or_default();
            for member in arr {
                acc = callback_call(runtime, &func, vec![acc, member], ctx, "array:fold-left")?;
            }
            Ok(acc)
        }
        "fold-right" => {
            let arr = array_arg(args, 0, "array:fold-right")?;
            let mut acc = args.get(1).cloned().unwrap_or_default();
            let func = args.get(2).cloned().unwrap_or_default();
            for member in arr.into_iter().rev() {
                acc = callback_call(runtime, &func, vec![member, acc], ctx, "array:fold-right")?;
            }
            Ok(acc)
        }
        "sort" => {
            let mut arr = array_arg(args, 0, "array:sort")?;
            arr.sort_by(|a, b| match (a.first(), b.first()) {
                (Some(x), Some(y)) => compare_items_pub(x, y),
                _ => Ordering::Equal,
            });
            Ok(vec![Item::Array(arr)])
        }
        _ => Err(err("XPST0017", format!("unknown array function array:{}", local))),
    }
}

// ---------------------------------------------------------------------------
// Extensions
// ---------------------------------------------------------------------------

fn xidel_extract(args: &[Sequence]) -> XResult<Sequence> {
    let input = s_arg(args, 0);
    let pattern = s_arg(args, 1);
    let flags = if args.len() > 3 { s_arg(args, 3) } else { String::new() };
    let re = build_regex(&pattern, &flags).map_err(|e| err("FORX0002", e))?;
    let mut out = Vec::new();
    let match_groups: Option<Vec<i64>> = if args.len() > 2 && !args[2].is_empty() {
        Some(args[2].iter().filter_map(|i| i.to_i64()).collect())
    } else {
        None
    };
    for caps in re.captures_iter(&input) {
        if let Some(groups) = &match_groups {
            for g in groups {
                let idx = if *g < 0 { 0 } else { *g as usize };
                if let Some(m) = caps.get(idx) {
                    out.push(Item::String(m.as_str().to_string()));
                }
            }
        } else if let Some(m) = caps.get(0) {
            out.push(Item::String(m.as_str().to_string()));
        }
    }
    Ok(out)
}

fn x_integer(args: &[Sequence]) -> XResult<Sequence> {
    let s = s_arg(args, 0);
    let t = s.trim();
    let (neg, rest) = if let Some(r) = t.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = t.strip_prefix('+') {
        (false, r)
    } else {
        (false, t)
    };
    let (base, digits) = if let Some(r) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
        (16, r)
    } else if let Some(r) = rest.strip_prefix("0b").or_else(|| rest.strip_prefix("0B")) {
        (2, r)
    } else if let Some(r) = rest.strip_prefix("0o").or_else(|| rest.strip_prefix("0O")) {
        (8, r)
    } else if args.len() > 1 {
        (int_arg(args, 1, 10) as u32, rest)
    } else {
        (10, rest)
    };
    match i64::from_str_radix(digits, base) {
        Ok(v) => Ok(vec![Item::Int(if neg { -v } else { v })]),
        Err(_) => Ok(Vec::new()),
    }
}

fn x_integer_to_base(args: &[Sequence]) -> XResult<Sequence> {
    let n = int_arg(args, 0, 0);
    let base = int_arg(args, 1, 10).clamp(2, 36) as u32;
    let digits = "0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return Ok(vec![Item::String("0".into())]);
    }
    let neg = n < 0;
    let mut v = n.unsigned_abs();
    let mut out = Vec::new();
    while v > 0 {
        out.push(digits.as_bytes()[(v % base as u64) as usize] as char);
        v /= base as u64;
    }
    if neg {
        out.push('-');
    }
    out.reverse();
    Ok(vec![Item::String(out.into_iter().collect())])
}

fn format_number_picture(n: f64, picture: &str) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n < 0.0 { "-INF".into() } else { "INF".into() };
    }
    let mut p = picture;
    let mut percent = false;
    if p.ends_with('%') {
        percent = true;
        p = &p[..p.len() - 1];
    } else if p.ends_with('\u{2030}') {
        p = &p[..p.len() - 1];
    }
    let mut value = if percent { n * 100.0 } else { n };
    let negative = value < 0.0;
    value = value.abs();
    let decimals = match p.split_once('.') {
        Some((_, frac)) => frac.chars().filter(|c| *c == '0' || *c == '#').count(),
        None => 0,
    };
    let min_decimals = match p.split_once('.') {
        Some((_, frac)) => frac.chars().filter(|c| *c == '0').count(),
        None => 0,
    };
    let use_grouping = p.contains(',');
    let integer_min = p
        .split('.')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| *c == '0')
        .count();
    let mut s = format!("{:.*}", decimals, value);
    if min_decimals < decimals {
        // trim optional trailing zeros
        while s.contains('.') && s.ends_with('0') && s.split('.').nth(1).map(|f| f.len()).unwrap_or(0) > min_decimals {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    let (int_part, frac_part) = match s.split_once('.') {
        Some((a, b)) => (a.to_string(), Some(b.to_string())),
        None => (s.clone(), None),
    };
    let mut int_final = int_part.clone();
    if use_grouping {
        let mut grouped = String::new();
        for (i, ch) in int_part.chars().rev().enumerate() {
            if i > 0 && i % 3 == 0 {
                grouped.push(',');
            }
            grouped.push(ch);
        }
        int_final = grouped.chars().rev().collect();
    }
    while int_final.chars().filter(|c| c.is_ascii_digit()).count() < integer_min {
        int_final.insert(0, '0');
    }
    let mut out = String::new();
    if negative && (value != 0.0) {
        out.push('-');
    }
    out.push_str(&int_final);
    if let Some(f) = frac_part {
        if !f.is_empty() {
            out.push('.');
            out.push_str(&f);
        }
    }
    if percent {
        out.push('%');
    }
    out
}

fn extract_dt_part(s: &str, part: usize) -> Sequence {
    let date = s.split('T').next().unwrap_or(s);
    let nums: Vec<&str> = date.split('-').collect();
    match part {
        0 => nums.first().and_then(|x| x.parse::<i64>().ok()).map(|x| vec![Item::Int(x)]).unwrap_or_default(),
        1 => nums.get(1).and_then(|x| x.parse::<i64>().ok()).map(|x| vec![Item::Int(x)]).unwrap_or_default(),
        2 => nums
            .get(2)
            .and_then(|x| x.split('+').next().unwrap_or(x).parse::<i64>().ok())
            .map(|x| vec![Item::Int(x)])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn node_path(n: &NodeRef) -> String {
    if let Some(a) = n.attribute() {
        return format!("{}/@{}", node_path(&NodeRef { doc: n.doc.clone(), id: a.owner, attr: None }), n.local_name());
    }
    if n.is_document() {
        return String::new();
    }
    let mut parts = Vec::new();
    let mut cur = Some(n.clone());
    while let Some(c) = cur {
        if c.is_document() {
            break;
        }
        if c.is_element() {
            let name = c.local_name();
            let idx = match c.parent() {
                Some(p) => {
                    let same: Vec<NodeRef> = p
                        .children()
                        .into_iter()
                        .filter(|ch| ch.is_element() && ch.local_name() == name)
                        .collect();
                    same.iter().position(|x| x == &c).map(|i| i + 1).unwrap_or(1)
                }
                None => 1,
            };
            parts.push(format!("{}[{}]", name, idx));
        } else if c.is_text() {
            parts.push("text()".into());
        } else if c.is_comment() {
            parts.push("comment()".into());
        }
        cur = c.parent();
    }
    parts.reverse();
    format!("/{}", parts.join("/"))
}

pub fn serialize_sequence_xml(seq: &Sequence) -> String {
    let mut parts = Vec::new();
    for it in seq {
        match it {
            Item::Typed(inner, _) => {
                parts.push(serialize_sequence_xml(&vec![(**inner).clone()]))
            }
            Item::Node(n) => parts.push(n.outer_xml()),
            Item::String(s) => parts.push(escape_text(s)),
            Item::Bool(b) => parts.push(b.to_string()),
            Item::Int(i) => parts.push(i.to_string()),
            Item::Float(f) => parts.push(format_double(*f)),
            Item::Null => parts.push("null".into()),
            Item::Object(_) | Item::Array(_) => parts.push(serialize_json_item(it, true)),
            Item::Function(_) => {}
        }
    }
    parts.join(" ")
}

fn load_text_resource(runtime: &mut Runtime, url: &str) -> XResult<String> {
    load_text_resource_enc(runtime, url, None)
}

fn load_text_resource_enc(runtime: &mut Runtime, url: &str, enc: Option<&str>) -> XResult<String> {
    let resolved = Runtime::resolve_url(url, runtime.base_url.as_deref());
    if resolved.starts_with("http://") || resolved.starts_with("https://") {
        if !runtime.config.allow_network {
            return Err(err("FODC0002", "network access is disabled"));
        }
        let opts = RequestOptions::default();
        let resp = runtime
            .http
            .fetch(&resolved, &opts)
            .map_err(|e| err("FODC0002", e))?;
        if resp.status >= 400 {
            return Err(err("FODC0002", format!("HTTP {} for {}", resp.status, resolved)));
        }
        return Ok(decode_body(&resp.bytes, resp.content_type.as_deref(), enc));
    }
    let path = if let Some(p) = resolved.strip_prefix("file://") {
        percent_decode(p)
    } else {
        resolved
    };
    let bytes = fs::read(&path).map_err(|e| err("FODC0002", format!("cannot read `{}`: {}", path, e)))?;
    Ok(decode_body(&bytes, None, enc))
}

// ---------------------------------------------------------------------------
// Forms and HTTP request objects
// ---------------------------------------------------------------------------

fn collect_form_params(node: &NodeRef) -> Vec<(String, String)> {
    let mut params: Vec<(String, String)> = Vec::new();
    for el in node.descendants() {
        if !el.is_element() {
            continue;
        }
        let ln = el.local_name().to_ascii_lowercase();
        let name = match el.attr_ci("name") {
            Some(n) if !n.is_empty() => n.to_string(),
            _ => continue,
        };
        if el.attr_ci("disabled").is_some() {
            continue;
        }
        match ln.as_str() {
            "input" => {
                let typ = el.attr_ci("type").unwrap_or("text").to_ascii_lowercase();
                if matches!(typ.as_str(), "submit" | "button" | "reset" | "image" | "file") {
                    continue;
                }
                if matches!(typ.as_str(), "checkbox" | "radio") && el.attr_ci("checked").is_none() {
                    continue;
                }
                let val = el.attr_ci("value").unwrap_or(if typ == "checkbox" || typ == "radio" { "on" } else { "" });
                params.push((name.to_string(), val.to_string()));
            }
            "textarea" => {
                params.push((name.to_string(), el.string_value()));
            }
            "select" => {
                let options: Vec<NodeRef> = el
                    .descendants()
                    .into_iter()
                    .filter(|o| o.is_element() && o.local_name().eq_ignore_ascii_case("option"))
                    .collect();
                let selected: Vec<&NodeRef> = options
                    .iter()
                    .filter(|o| o.attr_ci("selected").is_some())
                    .collect();
                let multiple = el.attr_ci("multiple").is_some();
                let chosen: Vec<&NodeRef> = if multiple {
                    selected
                } else if let Some(first) = selected.first() {
                    vec![*first]
                } else {
                    options.first().into_iter().collect()
                };
                for o in chosen {
                    let val = o.attr_ci("value").map(|v| v.to_string()).unwrap_or_else(|| o.string_value());
                    params.push((name.to_string(), val));
                }
            }
            _ => {}
        }
    }
    params
}

fn parse_override_params(item: &Item) -> Vec<(String, String)> {
    match item {
        Item::Object(props) => props
            .iter()
            .map(|(k, v)| {
                let val = if v.len() == 1 {
                    v[0].string_value()
                } else {
                    v.iter().map(|i| i.string_value()).collect::<Vec<_>>().join(",")
                };
                (k.clone(), val)
            })
            .collect(),
        Item::Array(members) => members
            .iter()
            .filter_map(|m| m.first())
            .filter_map(|it| match it {
                Item::Object(props) => Some(
                    props
                        .iter()
                        .map(|(k, v)| (k.clone(), v.first().map(|i| i.string_value()).unwrap_or_default())),
                ),
                _ => None,
            })
            .flatten()
            .collect(),
        Item::String(s) => url::form_urlencoded::parse(s.as_bytes())
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        _ => Vec::new(),
    }
}

fn encode_params(params: &[(String, String)]) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in params {
        ser.append_pair(k, v);
    }
    ser.finish()
}

fn apply_overrides(params: &mut Vec<(String, String)>, overrides: &[(String, String)]) {
    for (k, v) in overrides {
        if let Some((_, existing)) = params.iter_mut().find(|(ek, _)| ek == k) {
            *existing = v.clone();
        } else {
            params.push((k.clone(), v.clone()));
        }
    }
}

fn make_form(runtime: &mut Runtime, args: &[Sequence], ctx: &EvalCtx, combine: bool) -> XResult<Sequence> {
    let mut base_url = String::new();
    let mut method = "GET".to_string();
    let mut params: Vec<(String, String)> = Vec::new();
    let mut other_props: Vec<(String, Sequence)> = Vec::new();
    if combine {
        let req = first(args, 0).cloned().unwrap_or(Item::Null);
        if let Item::Object(props) = &req {
            for (k, v) in props {
                match k.as_str() {
                    "url" => base_url = v.first().map(|i| i.string_value()).unwrap_or_default(),
                    "method" => method = v.first().map(|i| i.string_value()).unwrap_or_else(|| "GET".into()),
                    "post" => {
                        if let Some(s) = v.first() {
                            let s = s.string_value();
                            params = url::form_urlencoded::parse(s.as_bytes()).map(|(k, v)| (k.to_string(), v.to_string())).collect();
                        }
                    }
                    "headers" | "user-agent" | "type" | "error-handling" => other_props.push((k.clone(), v.clone())),
                    _ => {}
                }
            }
        }
    } else {
        let node = node_arg_or_err(args, ctx, "form")?;
        let form_node = if node.local_name().eq_ignore_ascii_case("form") {
            node
        } else {
            // Accept a document and use its first form.
            let forms: Vec<NodeRef> = node
                .descendants()
                .into_iter()
                .filter(|e| e.is_element() && e.local_name().eq_ignore_ascii_case("form"))
                .collect();
            forms.first().cloned().ok_or_else(|| err("XPTY0004", "form() argument does not contain a <form>"))?
        };
        let action = form_node.attr_ci("action").unwrap_or("").to_string();
        let doc_url = form_node.doc.url.clone().unwrap_or_default();
        base_url = if action.is_empty() {
            doc_url.clone()
        } else {
            Runtime::resolve_url(&action, Some(&doc_url))
        };
        method = form_node.attr_ci("method").unwrap_or("GET").to_ascii_uppercase();
        let enctype = form_node.attr_ci("enctype").unwrap_or("application/x-www-form-urlencoded").to_string();
        params = collect_form_params(&form_node);
        if enctype.to_ascii_lowercase().contains("multipart") {
            other_props.push(("type".into(), vec![Item::String("multipart".into())]));
        }
    }
    if args.len() > 1 {
        for over in &args[1] {
            let ov = parse_override_params(over);
            apply_overrides(&mut params, &ov);
        }
    }
    let mut props: Vec<(String, Sequence)> = Vec::new();
    props.push(("url".into(), vec![Item::String(base_url.clone())]));
    props.push(("method".into(), vec![Item::String(method.clone())]));
    if method.eq_ignore_ascii_case("GET") {
        let mut url = base_url;
        let encoded = encode_params(&params);
        if !encoded.is_empty() {
            if url.contains('?') {
                url.push('&');
            } else {
                url.push('?');
            }
            url.push_str(&encoded);
        }
        if let Some((_, v)) = props.iter_mut().find(|(k, _)| k == "url") {
            *v = vec![Item::String(url)];
        }
        props.push(("post".into(), vec![Item::String(String::new())]));
    } else {
        props.push(("post".into(), vec![Item::String(encode_params(&params))]));
    }
    props.extend(other_props);
    let _ = runtime;
    Ok(vec![Item::Object(props)])
}

fn x_request(runtime: &mut Runtime, args: &[Sequence], ctx: &EvalCtx) -> XResult<Sequence> {
    let _ = ctx;
    let Some(req) = first(args, 0).cloned() else {
        return Err(err("XPTY0004", "x:request expects a request object or URL"));
    };
    let mut url = String::new();
    let mut opts = RequestOptions::default();
    match &req {
        Item::String(s) => url = s.clone(),
        Item::Object(props) => {
            if let Some(v) = object_get(props, "url") {
                url = v.first().map(|i| i.string_value()).unwrap_or_default();
            }
            if let Some(v) = object_get(props, "method") {
                opts.method = Some(v.first().map(|i| i.string_value()).unwrap_or_default());
            }
            if let Some(v) = object_get(props, "post").or_else(|| object_get(props, "data")) {
                opts.post_data = Some(v.iter().map(|i| i.string_value()).collect::<Vec<_>>().join("&"));
            }
            if let Some(v) = object_get(props, "headers") {
                if let Some(Item::Object(h)) = v.first() {
                    for (k, val) in h {
                        opts.headers.push((k.clone(), val.first().map(|i| i.string_value()).unwrap_or_default()));
                    }
                } else {
                    for s in v.iter().map(|i| i.string_value()) {
                        if let Some((k, val)) = s.split_once(':') {
                            opts.headers.push((k.trim().to_string(), val.trim().to_string()));
                        }
                    }
                }
            }
            if let Some(v) = object_get(props, "user-agent") {
                opts.user_agent = Some(v.first().map(|i| i.string_value()).unwrap_or_default());
            }
            if let Some(v) = object_get(props, "timeout") {
                if let Ok(seconds) = v
                    .first()
                    .map(|i| i.string_value())
                    .unwrap_or_default()
                    .trim()
                    .parse::<f64>()
                {
                    if seconds.is_finite() && seconds > 0.0 {
                        opts.timeout_seconds = Some(seconds);
                    }
                }
            }
            if let Some(v) = object_get(props, "ca-certificate").or_else(|| object_get(props, "ca_certificate")) {
                opts.ca_certificate = Some(v.first().map(|i| i.string_value()).unwrap_or_default());
            }
            if let Some(v) = object_get(props, "ca-directory").or_else(|| object_get(props, "ca_directory")) {
                opts.ca_directory = Some(v.first().map(|i| i.string_value()).unwrap_or_default());
            }
        }
        _ => return Err(err("XPTY0004", "x:request expects an object or string")),
    }
    if url.is_empty() {
        return Err(err("XPTY0004", "x:request missing url"));
    }
    if !opts.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) && opts.post_data.is_some() {
        opts.headers.push(("Content-Type".into(), "application/x-www-form-urlencoded".into()));
    }
    let resp = if url.starts_with("http://") || url.starts_with("https://") {
        if !runtime.config.allow_network {
            return Err(err("FODC0002", "network access is disabled"));
        }
        runtime.http.fetch(&url, &opts).map_err(|e| err("FOER0000", e))?
    } else {
        let bytes = fs::read(&url).map_err(|e| err("FODC0002", e.to_string()))?;
        crate::http::HttpResponse {
            status: 200,
            url: fs::canonicalize(&url)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| url.clone()),
            headers: Vec::new(),
            content_type: None,
            bytes,
            set_cookies: Vec::new(),
        }
    };
    let content = decode_body(&resp.bytes, resp.content_type.as_deref(), None);
    let page: Page = runtime
        .parse_page_content(
            content,
            Some(resp.bytes.clone()),
            Some(resp.url.clone()),
            Some(resp.url.clone()),
            resp.content_type.clone(),
            InputFormat::Auto,
            Some(&url),
        )
        .map_err(|e| err("FOER0000", e))?;
    let mut props: Vec<(String, Sequence)> = Vec::new();
    props.push(("url".into(), vec![Item::String(resp.url.clone())]));
    props.push((
        "headers".into(),
        resp.headers
            .iter()
            .map(|(k, v)| Item::String(format!("{}: {}", k, v)))
            .collect(),
    ));
    props.push(("raw".into(), vec![Item::String(page.raw.clone())]));
    if let Some(ct) = &resp.content_type {
        props.push(("type".into(), vec![Item::String(ct.clone())]));
    }
    props.push(("status".into(), vec![Item::Int(resp.status as i64)]));
    if let Some(j) = &page.json {
        props.push(("json".into(), j.clone()));
    }
    if let Some(d) = &page.doc {
        props.push(("doc".into(), vec![Item::Node(d.clone())]));
    }
    Ok(vec![Item::Object(props)])
}

// ---------------------------------------------------------------------------
// File module
// ---------------------------------------------------------------------------

fn file_arg(args: &[Sequence], i: usize, fname: &str) -> XResult<String> {
    if let Some(it) = first(args, i) {
        Ok(it.string_value())
    } else {
        Err(err("XPTY0004", format!("{} requires a path argument", fname)))
    }
}

fn encoding_for(name: Option<&str>) -> &'static encoding_rs::Encoding {
    match name {
        Some(n) => encoding_rs::Encoding::for_label(n.trim().as_bytes()).unwrap_or(encoding_rs::UTF_8),
        None => encoding_rs::UTF_8,
    }
}

fn split_byte_lines(bytes: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'\r' || bytes[index] == b'\n' {
            lines.push(&bytes[start..index]);
            if bytes[index] == b'\r' && index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
                index += 2;
            } else {
                index += 1;
            }
            start = index;
        } else {
            index += 1;
        }
    }
    if start < bytes.len() {
        lines.push(&bytes[start..]);
    }
    lines
}

fn file_function(local: &str, args: &[Sequence], _runtime: &mut Runtime) -> XResult<Sequence> {
    let one_path = |args: &[Sequence], local: &str| file_arg(args, 0, local);
    match local {
        "read-text" => {
            let path = one_path(args, local)?;
            let enc = if args.len() > 1 { Some(s_arg(args, 1)) } else { None };
            let bytes = fs::read(&path).map_err(|e| err("FODC0002", format!("cannot read `{}`: {}", path, e)))?;
            if let Some(encoding) = enc {
                Ok(vec![Item::String(decode_body(&bytes, None, Some(&encoding)))])
            } else {
                Ok(vec![Item::String(bytes_to_output_string(&bytes))])
            }
        }
        "read-text-lines" => {
            let path = one_path(args, local)?;
            let enc = if args.len() > 1 { Some(s_arg(args, 1)) } else { None };
            let bytes = fs::read(&path).map_err(|e| err("FODC0002", format!("cannot read `{}`: {}", path, e)))?;
            let buffer = match enc {
                Some(encoding) => decode_body(&bytes, None, Some(&encoding)).into_bytes(),
                None => bytes,
            };
            let raw = args.len() <= 1;
            Ok(split_byte_lines(&buffer)
                .into_iter()
                .map(|line| {
                    let text = if raw {
                        bytes_to_output_string(line)
                    } else {
                        String::from_utf8_lossy(line).to_string()
                    };
                    Item::String(text)
                })
                .collect())
        }
        "write-text" | "append-text" => {
            let path = one_path(args, local)?;
            let text = s_arg(args, 1);
            let enc = if args.len() > 2 { Some(s_arg(args, 2)) } else { None };
            let (out, _, _) = encoding_for(enc.as_deref()).encode(&text);
            let mut f = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(local == "append-text")
                .truncate(local == "write-text")
                .open(&path)
                .map_err(|e| err("FODC0002", format!("cannot open `{}`: {}", path, e)))?;
            f.write_all(&out).map_err(|e| err("FODC0002", e.to_string()))?;
            Ok(Vec::new())
        }
        "write-text-lines" | "append-text-lines" => {
            let path = one_path(args, local)?;
            let enc = if args.len() > 2 { Some(s_arg(args, 2)) } else { None };
            let items = args.get(1).cloned().unwrap_or_default();
            let text = items.iter().map(|i| i.string_value()).collect::<Vec<_>>().join("\n") + "\n";
            let (out, _, _) = encoding_for(enc.as_deref()).encode(&text);
            let mut f = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(local == "append-text-lines")
                .truncate(local == "write-text-lines")
                .open(&path)
                .map_err(|e| err("FODC0002", format!("cannot open `{}`: {}", path, e)))?;
            f.write_all(&out).map_err(|e| err("FODC0002", e.to_string()))?;
            Ok(Vec::new())
        }
        "read-binary" => {
            let path = one_path(args, local)?;
            let bytes = fs::read(&path).map_err(|e| err("FODC0002", e.to_string()))?;
            let start = args.get(1).and_then(|s| s.first()).and_then(|i| i.to_i64()).unwrap_or(0).max(0) as usize;
            let len = args.get(2).and_then(|s| s.first()).and_then(|i| i.to_i64()).map(|l| l.max(0) as usize);
            if start > bytes.len() {
                return Err(err("file:out-of-range", "file:read-binary offset out of range"));
            }
            let end = match len {
                Some(l) => {
                    if start + l > bytes.len() {
                        return Err(err("file:out-of-range", "file:read-binary length out of range"));
                    }
                    start + l
                }
                None => bytes.len(),
            };
            Ok(vec![Item::String(base64_encode(&bytes[start..end]))])
        }
        "write-binary" | "append-binary" => {
            let path = one_path(args, local)?;
            let data = base64_decode(&s_arg(args, 1)).unwrap_or_else(|| s_arg(args, 1).into_bytes());
            if local == "write-binary" && args.len() >= 3 {
                let offset = args
                    .get(2)
                    .and_then(|sequence| sequence.first())
                    .and_then(|item| item.to_i64())
                    .filter(|offset| *offset >= 0)
                    .ok_or_else(|| err("file:out-of-range", "file:write-binary offset out of range"))?
                    as u64;
                let mut f = fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .read(true)
                    .write(true)
                    .open(&path)
                    .map_err(|e| err("FODC0002", e.to_string()))?;
                let length = f
                    .metadata()
                    .map_err(|e| err("FODC0002", e.to_string()))?
                    .len();
                if offset > length {
                    return Err(err("file:out-of-range", "file:write-binary offset out of range"));
                }
                f.seek(SeekFrom::Start(offset))
                    .map_err(|e| err("FODC0002", e.to_string()))?;
                f.write_all(&data).map_err(|e| err("FODC0002", e.to_string()))?;
            } else {
                let mut f = fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .append(local == "append-binary")
                    .truncate(local == "write-binary")
                    .open(&path)
                    .map_err(|e| err("FODC0002", e.to_string()))?;
                f.write_all(&data).map_err(|e| err("FODC0002", e.to_string()))?;
            }
            Ok(Vec::new())
        }
        "write" | "append" => {
            let path = one_path(args, local)?;
            let items = args.get(1).cloned().unwrap_or_default();
            let text = serialize_sequence_xml(&items);
            let mut f = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(local == "append")
                .truncate(local == "write")
                .open(&path)
                .map_err(|e| err("FODC0002", e.to_string()))?;
            f.write_all(text.as_bytes()).map_err(|e| err("FODC0002", e.to_string()))?;
            Ok(Vec::new())
        }
        "exists" => {
            let path = one_path(args, local)?;
            Ok(vec![Item::Bool(Path::new(&path).exists())])
        }
        "is-dir" => {
            let path = one_path(args, local)?;
            Ok(vec![Item::Bool(Path::new(&path).is_dir())])
        }
        "is-file" => {
            let path = one_path(args, local)?;
            Ok(vec![Item::Bool(Path::new(&path).is_file())])
        }
        "size" => {
            let path = one_path(args, local)?;
            let meta = fs::metadata(&path).map_err(|e| err("FODC0002", e.to_string()))?;
            // Metadata::len() is the directory inode size on Unix (commonly
            // 4096), not the size of a regular file. EXPath file:size is 0 for
            // directories; keep that behaviour on every platform.
            let size = if meta.is_dir() { 0 } else { meta.len() };
            Ok(vec![Item::Int(size as i64)])
        }
        "last-modified" => {
            let path = one_path(args, local)?;
            let meta = fs::metadata(&path).map_err(|e| err("FODC0002", e.to_string()))?;
            let modified = meta.modified().map_err(|e| err("FODC0002", e.to_string()))?;
            let secs = modified.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let dt = chrono::DateTime::<chrono::Utc>::from_timestamp(secs as i64, 0).unwrap_or_default();
            Ok(vec![Item::String(dt.format("%Y-%m-%dT%H:%M:%SZ").to_string())])
        }
        "name" => {
            let path = one_path(args, local)?;
            Ok(vec![Item::String(
                Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            )])
        }
        "parent" => {
            let path = one_path(args, local)?;
            Ok(Path::new(&path)
                .parent()
                .map(|p| vec![Item::String(p.to_string_lossy().to_string())])
                .unwrap_or_default())
        }
        "resolve-path" => {
            let path = one_path(args, local)?;
            let base = if args.len() > 1 {
                s_arg(args, 1)
            } else {
                std::env::current_dir().map(|d| d.to_string_lossy().to_string()).unwrap_or_default()
            };
            let p = Path::new(&base).join(&path);
            let resolved = if p.exists() {
                fs::canonicalize(&p).unwrap_or(p)
            } else {
                normalize_path(&p)
            };
            Ok(vec![Item::String(resolved.to_string_lossy().to_string())])
        }
        "path-to-uri" => {
            let path = one_path(args, local)?;
            let abs = if Path::new(&path).is_absolute() {
                PathBuf::from(&path)
            } else {
                std::env::current_dir().unwrap_or_default().join(&path)
            };
            let s = abs.to_string_lossy().replace('\\', "/");
            let mut out = String::from("file://");
            for ch in s.chars() {
                if ch.is_ascii_alphanumeric() || "/-._~:".contains(ch) {
                    out.push(ch);
                } else {
                    let mut buf = [0u8; 4];
                    for b in ch.encode_utf8(&mut buf).as_bytes() {
                        out.push_str(&format!("%{:02X}", b));
                    }
                }
            }
            Ok(vec![Item::String(out)])
        }
        "path-to-native" => {
            let path = one_path(args, local)?;
            let raw = Path::new(&path);
            let expanded = if raw.is_absolute() {
                raw.to_path_buf()
            } else {
                std::env::current_dir().unwrap_or_default().join(raw)
            };
            let normalized = normalize_path(&expanded);
            if !normalized.exists() {
                return Err(err(
                    "file:not-found",
                    format!("Path does not exist: {}", path),
                ));
            }
            let mut result = normalized.to_string_lossy().to_string();
            if cfg!(windows) {
                if let Some(stripped) = result.strip_prefix(r"\\?\") {
                    result = stripped.to_string();
                }
            }
            if normalized.is_dir() && !result.ends_with('/') && !result.ends_with('\\') {
                result.push(std::path::MAIN_SEPARATOR);
            }
            Ok(vec![Item::String(result)])
        }
        "dir-separator" => Ok(vec![Item::String(std::path::MAIN_SEPARATOR.to_string())]),
        "path-separator" => Ok(vec![Item::String(if cfg!(windows) { ";" } else { ":" }.into())]),
        "line-separator" => Ok(vec![Item::String(if cfg!(windows) { "\r\n" } else { "\n" }.into())]),
        "temp-dir" => {
            let mut temp = std::env::temp_dir().to_string_lossy().to_string();
            if !temp.ends_with('/') && !temp.ends_with('\\') {
                temp.push(std::path::MAIN_SEPARATOR);
            }
            Ok(vec![Item::String(temp)])
        }
        "current-dir" => Ok(vec![Item::String(
            std::env::current_dir().map(|d| d.to_string_lossy().to_string()).unwrap_or_default(),
        )]),
        "base-dir" => Ok(vec![Item::String(
            std::env::current_dir().map(|d| d.to_string_lossy().to_string()).unwrap_or_default(),
        )]),
        "create-dir" => {
            let path = one_path(args, local)?;
            fs::create_dir_all(&path).map_err(|e| err("FODC0002", e.to_string()))?;
            Ok(Vec::new())
        }
        "delete" => {
            let path = one_path(args, local)?;
            let recursive = bool_arg(args, 1, false);
            let p = Path::new(&path);
            if p.is_dir() {
                if recursive {
                    fs::remove_dir_all(p)
                } else {
                    fs::remove_dir(p)
                }
            } else {
                fs::remove_file(p)
            }
            .map_err(|e| err("FODC0002", e.to_string()))?;
            Ok(Vec::new())
        }
        "create-temp-file" | "create-temp-dir" => {
            let prefix = if args.is_empty() { "rxidel".to_string() } else { s_arg(args, 0) };
            let suffix = if args.len() > 1 { s_arg(args, 1) } else { String::new() };
            let dir = if args.len() > 2 { PathBuf::from(s_arg(args, 2)) } else { std::env::temp_dir() };
            let mut path = None;
            for attempt in 0..1000u32 {
                let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
                let name = format!("{}{}{}{}", prefix, nanos, attempt, suffix);
                let p = dir.join(name);
                if local == "create-temp-dir" {
                    if fs::create_dir(&p).is_ok() {
                        path = Some(p);
                        break;
                    }
                } else if fs::OpenOptions::new().write(true).create_new(true).open(&p).is_ok() {
                    path = Some(p);
                    break;
                }
            }
            let p = path.ok_or_else(|| err("FODC0002", "cannot create temporary file/directory"))?;
            Ok(vec![Item::String(p.to_string_lossy().to_string())])
        }
        "copy" => {
            let src = one_path(args, local)?;
            let dst = file_arg(args, 1, local)?;
            copy_recursive(Path::new(&src), Path::new(&dst)).map_err(|e| err("FODC0002", e.to_string()))?;
            Ok(Vec::new())
        }
        "move" => {
            let src = one_path(args, local)?;
            let dst = file_arg(args, 1, local)?;
            if fs::rename(&src, &dst).is_err() {
                copy_recursive(Path::new(&src), Path::new(&dst)).map_err(|e| err("FODC0002", e.to_string()))?;
                let p = Path::new(&src);
                if p.is_dir() {
                    fs::remove_dir_all(p).map_err(|e| err("FODC0002", e.to_string()))?;
                } else {
                    fs::remove_file(p).map_err(|e| err("FODC0002", e.to_string()))?;
                }
            }
            Ok(Vec::new())
        }
        "list" => {
            let dir = one_path(args, local)?;
            let recursive = bool_arg(args, 1, false);
            let pattern = if args.len() > 2 && !args[2].is_empty() { Some(s_arg(args, 2)) } else { None };
            let re = match pattern {
                Some(p) => Some(build_regex(&p, "").map_err(|e| err("FORX0002", e))?),
                None => None,
            };
            let mut out = Vec::new();
            collect_list(Path::new(&dir), "", recursive, re.as_ref(), &mut out).map_err(|e| err("FODC0002", e.to_string()))?;
            Ok(out.into_iter().map(Item::String).collect())
        }
        "children" => {
            let dir = one_path(args, local)?;
            let mut out = Vec::new();
            let rd = fs::read_dir(&dir).map_err(|e| err("FODC0002", e.to_string()))?;
            for entry in rd.flatten() {
                out.push(Item::String(format!("{}/{}", dir.trim_end_matches(['/', '\\']), entry.file_name().to_string_lossy())));
            }
            Ok(out)
        }
        "base64Binary" | "base64-encode" => Ok(vec![Item::String(base64_encode(s_arg(args, 0).as_bytes()))]),
        "base64-decode" => Ok(vec![Item::String(String::from_utf8_lossy(&base64_decode(&s_arg(args, 0)).unwrap_or_default()).to_string())]),
        _ => Err(err("XPST0017", format!("unknown file function file:{}", local))),
    }
}

fn normalize_path(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dst)?;
    }
    Ok(())
}

fn collect_list(dir: &Path, prefix: &str, recursive: bool, re: Option<&regex::Regex>, out: &mut Vec<String>) -> std::io::Result<()> {
    let rd = fs::read_dir(dir)?;
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{}/{}", prefix, name)
        };
        if re.map(|r| r.is_match(&rel)).unwrap_or(true) {
            out.push(rel.clone());
        }
        if recursive && entry.path().is_dir() {
            collect_list(&entry.path(), &rel, true, re, out)?;
        }
    }
    Ok(())
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let filtered: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in filtered {
        if b == b'=' {
            break;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

fn xml_json_text(value: &serde_json::Value) -> String {
    const FN_NS: &str = "http://www.w3.org/2005/xpath-functions";
    fn render(value: &serde_json::Value, key: Option<&str>) -> String {
        let (name, text) = match value {
            serde_json::Value::Null => ("null", None),
            serde_json::Value::Bool(flag) => ("boolean", Some(if *flag { "true" } else { "false" }.to_string())),
            serde_json::Value::Number(number) => ("number", Some(number.to_string())),
            serde_json::Value::String(text) => ("string", Some(text.clone())),
            serde_json::Value::Array(_) => ("array", None),
            serde_json::Value::Object(_) => ("map", None),
        };
        let key_attr = key
            .map(|key| {
                let escaped = key
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('"', "&quot;");
                format!(" key=\"{}\"", escaped)
            })
            .unwrap_or_default();
        let content = if let Some(text) = text {
            escape_text(&text).to_string()
        } else if let serde_json::Value::Array(items) = value {
            items.iter().map(|item| render(item, None)).collect::<String>()
        } else if let serde_json::Value::Object(entries) = value {
            entries.iter().map(|(key, item)| render(item, Some(key))).collect::<String>()
        } else {
            String::new()
        };
        format!("<{}{}>{}</{}>", name, key_attr, content, name)
    }
    let root = render(value, None);
    let mut with_namespace = String::with_capacity(root.len() + 50);
    if let Some(end) = root.find('>') {
        with_namespace.push_str(&root[..end]);
        with_namespace.push_str(" xmlns=\"");
        with_namespace.push_str(FN_NS);
        with_namespace.push('"');
        with_namespace.push_str(&root[end..]);
    } else {
        with_namespace.push_str(&root);
    }
    with_namespace
}

fn json_to_xml_builtin(args: &[Sequence]) -> XResult<Sequence> {
    let text = s_arg(args, 0);
    let value: serde_json::Value = serde_json::from_str(text.trim())
        .map_err(|error| err("FOJS0001", format!("invalid JSON: {}", error)))?;
    let document = crate::dom::parse_xml_document(&xml_json_text(&value), None, InputFormat::Xml)
        .map_err(|error| err("FOJS0001", format!("cannot construct JSON XML: {}", error)))?;
    Ok(vec![Item::Node(NodeRef::document(document))])
}

fn xml_json_value(node: &NodeRef) -> Result<serde_json::Value, String> {
    let name = node.local_name();
    match name.as_str() {
        "map" => {
            let mut map = serde_json::Map::new();
            for child in node.children().into_iter().filter(|child| child.is_element()) {
                let key = child.attr("key").ok_or_else(|| "JSON map entry lacks key attribute".to_string())?;
                map.insert(key.to_string(), xml_json_value(&child)?);
            }
            Ok(serde_json::Value::Object(map))
        }
        "array" => {
            let mut items = Vec::new();
            for child in node.children().into_iter().filter(|child| child.is_element()) {
                items.push(xml_json_value(&child)?);
            }
            Ok(serde_json::Value::Array(items))
        }
        "string" => Ok(serde_json::Value::String(node.string_value())),
        "number" => serde_json::from_str(node.string_value().trim())
            .map_err(|_| "invalid number in JSON XML".to_string()),
        "boolean" => match node.string_value().trim() {
            "true" | "1" => Ok(serde_json::Value::Bool(true)),
            "false" | "0" => Ok(serde_json::Value::Bool(false)),
            _ => Err("invalid boolean in JSON XML".to_string()),
        },
        "null" => Ok(serde_json::Value::Null),
        _ => Err(format!("unexpected element {} in JSON XML", name)),
    }
}

fn xml_to_json_builtin(args: &[Sequence]) -> XResult<Sequence> {
    let node = first(args, 0)
        .and_then(|item| item.as_node())
        .cloned()
        .ok_or_else(|| err("FOJS0001", "xml-to-json expects a node"))?;
    let root = if node.is_document() {
        node.children()
            .into_iter()
            .find(|child| child.is_element())
            .ok_or_else(|| err("FOJS0001", "document has no JSON XML element"))?
    } else {
        node
    };
    let value = xml_json_value(&root).map_err(|message| err("FOJS0001", message))?;
    serde_json::to_string(&value)
        .map(|text| vec![Item::String(text)])
        .map_err(|error| err("FOJS0001", error.to_string()))
}

fn request_decode_builtin(args: &[Sequence]) -> XResult<Sequence> {
    let text = s_arg(args, 0);
    let url = url::Url::parse(text.trim())
        .map_err(|error| err("FORG0001", format!("invalid URL: {}", error)))?;
    let mut properties: Vec<(String, Sequence)> = Vec::new();
    macro_rules! text_property {
        ($name:expr, $value:expr) => {
            properties.push(($name.to_string(), vec![Item::String($value.to_string())]));
        };
    }
    text_property!("protocol", url.scheme());
    text_property!("username", url.username());
    text_property!("password", url.password().unwrap_or(""));
    text_property!("host", url.host_str().unwrap_or(""));
    properties.push((
        "port".to_string(),
        url.port().map(|port| vec![Item::Int(port as i64)]).unwrap_or_default(),
    ));
    text_property!("path", url.path());
    text_property!("query", url.query().unwrap_or(""));
    text_property!("target", url.path());
    let params: Vec<Sequence> = url::form_urlencoded::parse(url.query().unwrap_or("").as_bytes())
        .map(|(name, value)| {
            vec![Item::Object(vec![
                ("name".to_string(), vec![Item::String(name.into_owned())]),
                ("value".to_string(), vec![Item::String(value.into_owned())]),
            ])]
        })
        .collect();
    properties.push(("params".to_string(), vec![Item::Array(params)]));
    Ok(vec![Item::Object(properties)])
}

fn replace_nodes_builtin(runtime: &mut Runtime, args: &[Sequence], ctx: &EvalCtx) -> XResult<Sequence> {
    let targets = args.first().cloned().unwrap_or_default();
    let replacement = args.get(1).cloned().unwrap_or_default();
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let mut captured = std::collections::HashMap::new();
    captured.insert("__rx_target".to_string(), targets.clone());
    captured.insert("__rx_replacement".to_string(), replacement);
    let condition = Expr::Binary {
        op: BinaryOp::Is,
        lhs: Box::new(Expr::Var("__rx_node".to_string())),
        rhs: Box::new(Expr::Var("__rx_target".to_string())),
    };
    let body = Expr::If {
        cond: Box::new(condition),
        then_expr: Box::new(Expr::Var("__rx_replacement".to_string())),
        else_expr: Box::new(Expr::Var("__rx_node".to_string())),
    };
    let function = Item::Function(std::rc::Rc::new(FunctionValue {
        name: None,
        kind: FunctionKind::Closure {
            params: vec![Param { name: "__rx_node".to_string(), type_name: None, default: None }],
            body,
            captured: vec![captured],
        },
        arity: Some(1),
    }));
    let mut roots: Vec<NodeRef> = Vec::new();
    for item in &targets {
        if let Some(node) = item.as_node() {
            let root = node.root();
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
    let functions = vec![function];
    let mut out = Vec::new();
    for root in roots {
        out.extend(transform_item(runtime, &Item::Node(root), &functions, ctx, 0, false)?);
    }
    Ok(out)
}

fn xsd_validate_builtin(runtime: &mut Runtime, args: &[Sequence]) -> XResult<Sequence> {
    use xsd_schema::validation::{
        drive_quick_xml_with, CollectingValidationSink, SchemaInfo, SchemaValidator,
        ValidationEventHandler, ValidationFlags,
    };
    use xsd_schema::ids::TypeKey;
    use xsd_schema::{load_and_process_schema, SchemaSet};

    struct TypeCollector {
        types: Vec<Option<TypeKey>>,
    }

    impl ValidationEventHandler for TypeCollector {
        type Error = std::convert::Infallible;

        fn after_element(
            &mut self,
            _view: xsd_schema::validation::ElementStartView<'_>,
            info: &SchemaInfo,
        ) -> Result<(), Self::Error> {
            self.types.push(info.schema_type);
            Ok(())
        }
    }

    let node = first(args, 0)
        .and_then(|item| item.as_node())
        .ok_or_else(|| err("XPTY0004", "validate-xsd expects a node as its first argument"))?;
    let schema_arg = s_arg(args, 1);
    let schema_text = if schema_arg.trim_start().starts_with('<') {
        schema_arg
    } else {
        fs::read_to_string(schema_arg.trim())
            .map_err(|error| err("FODC0002", format!("cannot read XSD schema: {}", error)))?
    };
    let mut schema_set = SchemaSet::new();
    load_and_process_schema(schema_text.as_bytes(), "memory.xsd", &mut schema_set, None)
        .map_err(|error| err("XQST0059", format!("cannot compile XSD schema: {}", error)))?;
    let validator = SchemaValidator::new(&schema_set, ValidationFlags::default());
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let instance = node.outer_xml();
    let mut collector = TypeCollector { types: Vec::new() };
    let (drive_result, end_result) = {
        let sink = CollectingValidationSink {
            errors: &mut errors,
            warnings: &mut warnings,
        };
        let mut runtime = validator.start_run(sink);
        let driven = drive_quick_xml_with(
            instance.as_bytes(),
            &mut runtime,
            &schema_set,
            &mut collector,
        );
        let ended = if driven.is_ok() {
            runtime.end_validation()
        } else {
            Ok(())
        };
        (driven, ended)
    };
    drive_result
        .map_err(|error| err("FODC0006", format!("cannot parse XML instance: {:?}", error)))?;
    end_result
        .map_err(|error| err("FODC0006", format!("cannot finish XML validation: {}", error)))?;
    if errors.is_empty() {
        fn elements(node: &NodeRef, out: &mut Vec<NodeRef>) {
            if node.is_element() {
                out.push(node.clone());
            }
            for child in node.children() {
                elements(&child, out);
            }
        }
        let mut document_elements = Vec::new();
        elements(node, &mut document_elements);
        if document_elements.len() == collector.types.len() {
            runtime
                .schema_types
                .retain(|(document_sequence, _), _| *document_sequence != node.doc.seq);
            for (element, type_key) in document_elements.iter().zip(collector.types.iter()) {
                let code = type_key
                    .and_then(|key| key.as_simple())
                    .and_then(|simple| schema_set.get_type_code(simple));
                runtime.schema_types.insert((element.doc.seq, element.id), code);
            }
        }
    }
    Ok(vec![Item::Bool(errors.is_empty())])
}

fn xslt_builtin(args: &[Sequence]) -> XResult<Sequence> {
    let source_node = first(args, 0)
        .and_then(|item| item.as_node())
        .ok_or_else(|| err("XPTY0004", "xslt expects a source node"))?;
    let stylesheet = match first(args, 1).and_then(|item| item.as_node()) {
        Some(node) => node.outer_xml(),
        None => s_arg(args, 1),
    };
    let source = source_node.outer_xml();
    let output = weft_xpath_ir::xslt::transform::transform_text(&stylesheet, Some(&source), None)
        .map_err(|code| err("XTDE0000", format!("XSLT transformation failed: {}", code)))?;
    if let Ok(document) = crate::dom::parse_xml_document(&output, None, InputFormat::XmlStrict) {
        Ok(vec![Item::Node(NodeRef::document(document))])
    } else {
        Ok(vec![Item::String(output)])
    }
}

fn standard_transform_builtin(args: &[Sequence]) -> XResult<Sequence> {
    let options = first(args, 0)
        .and_then(|item| match item.untyped() {
            Item::Object(properties) => Some(properties),
            _ => None,
        })
        .ok_or_else(|| err("XPTY0004", "fn:transform expects an options map"))?;
    let option_text = |name: &str| {
        object_get(options, name)
            .and_then(|value| value.first())
            .map(Item::string_value)
    };
    let stylesheet = if let Some(text) = option_text("stylesheet-text") {
        text
    } else if let Some(location) = option_text("stylesheet-location") {
        fs::read_to_string(location.trim())
            .map_err(|error| err("FODC0002", format!("cannot read stylesheet: {}", error)))?
    } else if let Some(node) = object_get(options, "stylesheet-node")
        .and_then(|value| value.first())
        .and_then(Item::as_node)
    {
        node.outer_xml()
    } else {
        return Err(err(
            "XTDE0000",
            "fn:transform needs stylesheet-text, stylesheet-location or stylesheet-node",
        ));
    };
    let source = if let Some(node) = object_get(options, "source-node")
        .and_then(|value| value.first())
        .and_then(Item::as_node)
    {
        Some(node.outer_xml())
    } else {
        option_text("source-file").map(|path| {
            fs::read_to_string(path.trim())
                .map_err(|error| err("FODC0002", format!("cannot read source: {}", error)))
        }).transpose()?
    };
    let template = option_text("initial-template");
    let output = weft_xpath_ir::xslt::transform::transform_text(
        &stylesheet,
        source.as_deref(),
        template.as_deref(),
    )
    .map_err(|code| err("XTDE0000", format!("XSLT transformation failed: {}", code)))?;
    let result = if let Ok(document) =
        crate::dom::parse_xml_document(&output, None, InputFormat::XmlStrict)
    {
        Item::Node(NodeRef::document(document))
    } else {
        Item::String(output)
    };
    Ok(vec![Item::Object(vec![
        ("output".to_string(), vec![result]),
        ("messages".to_string(), Vec::new()),
    ])])
}

fn load_xquery_module_builtin(runtime: &mut Runtime, args: &[Sequence]) -> XResult<Sequence> {
    let module_uri = s_arg(args, 0);
    if module_uri.is_empty() {
        return Err(err("XQST0059", "load-xquery-module needs a module URI"));
    }
    let options = first(args, 1).and_then(|item| match item.untyped() {
        Item::Object(properties) => Some(properties),
        _ => None,
    });
    let mut locations: Vec<String> = options
        .and_then(|properties| object_get(properties, "location-hints"))
        .map(|hints| hints.iter().map(Item::string_value).collect())
        .unwrap_or_default();
    if locations.is_empty() {
        locations.push(module_uri.clone());
    }
    let mut loaded_path = None;
    for location in &locations {
        if let Some(path) = crate::runtime::resolve_module_path(runtime, location, None) {
            loaded_path = Some(path);
            break;
        }
    }
    let path = loaded_path.ok_or_else(|| {
        err(
            "XQST0059",
            format!("cannot locate XQuery module `{}`", module_uri),
        )
    })?;
    crate::runtime::load_module_file(runtime, &path, None)
        .map_err(|message| err("XQST0059", message))?;
    let prefix = runtime
        .namespace_imports
        .get(&module_uri)
        .cloned()
        .ok_or_else(|| {
            err(
                "XQST0059",
                format!("loaded module does not declare namespace `{}`", module_uri),
            )
        })?;
    let prefix_with_colon = format!("{}:", prefix);
    let functions: Vec<(String, Sequence)> = runtime
        .functions
        .iter()
        .filter(|(name, _)| name.starts_with(&prefix_with_colon) && !name.starts_with("local:"))
        .map(|(name, declaration)| {
            let arity = declaration
                .params
                .iter()
                .filter(|parameter| parameter.default.is_none())
                .count();
            let function = Item::Function(std::rc::Rc::new(FunctionValue::named(name, arity)));
            (
                name.clone(),
                vec![Item::Object(vec![(
                    arity.to_string(),
                    vec![function],
                )])],
            )
        })
        .collect();
    let variables: Vec<(String, Sequence)> = runtime
        .globals
        .iter()
        .filter(|(name, _)| name.starts_with(&prefix_with_colon))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    Ok(vec![Item::Object(vec![
        ("functions".to_string(), vec![Item::Object(functions)]),
        ("variables".to_string(), vec![Item::Object(variables)]),
    ])])
}

fn collection_builtin(args: &[Sequence], uris_only: bool) -> XResult<Sequence> {
    let uri = s_arg(args, 0);
    if uri.is_empty() {
        return Err(err("FODC0002", "no default collection is configured"));
    }
    let windows_drive_path = uri.len() >= 3
        && uri.as_bytes()[1] == b':'
        && matches!(uri.as_bytes()[2], b'/' | b'\\');
    let path = if windows_drive_path {
        PathBuf::from(&uri)
    } else if let Ok(url) = url::Url::parse(&uri) {
        url.to_file_path()
            .map_err(|_| err("FODC0002", format!("unsupported collection URI `{}`", uri)))?
    } else {
        PathBuf::from(&uri)
    };
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map_err(|error| err("FODC0002", error.to_string()))?
            .join(path)
    };
    let mut files = Vec::new();
    if path.is_dir() {
        let entries = fs::read_dir(&path)
            .map_err(|error| err("FODC0002", format!("cannot read collection directory: {}", error)))?;
        for entry in entries {
            let entry = entry.map_err(|error| err("FODC0002", error.to_string()))?;
            let candidate = entry.path();
            if candidate.is_file()
                && candidate
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .map(|extension| matches!(extension.to_ascii_lowercase().as_str(), "xml" | "xhtml" | "html"))
                    .unwrap_or(false)
            {
                files.push(candidate);
            }
        }
        files.sort();
    } else if path.is_file() {
        files.push(path);
    } else {
        return Err(err("FODC0002", format!("collection does not exist: `{}`", uri)));
    }
    if uris_only {
        return files
            .into_iter()
            .map(|file| {
                url::Url::from_file_path(&file)
                    .map(|url| Item::String(url.to_string()))
                    .map_err(|_| err("FODC0002", "cannot form collection URI"))
            })
            .collect();
    }
    let mut documents = Vec::new();
    for file in files {
        let content = fs::read_to_string(&file)
            .map_err(|error| err("FODC0002", format!("cannot read collection member: {}", error)))?;
        let file_url = url::Url::from_file_path(&file).ok().map(|url| url.to_string());
        let document = crate::dom::parse_xml_document(&content, file_url, InputFormat::Xml)
            .map_err(|error| err("FODC0002", format!("cannot parse collection member: {}", error)))?;
        documents.push(Item::Node(NodeRef::document(document)));
    }
    Ok(documents)
}

fn rng_seed(text: &str) -> u64 {
    let mut state = 0xcbf29ce484222325u64;
    for byte in text.as_bytes() {
        state ^= u64::from(*byte);
        state = state.wrapping_mul(0x100000001b3);
    }
    state ^ 0x9e3779b97f4a7c15 | 1
}

fn rng_next(state: &mut u64) -> u64 {
    let mut value = *state;
    value ^= value >> 12;
    value ^= value << 25;
    value ^= value >> 27;
    *state = value;
    value.wrapping_mul(0x2545f4914f6cdd1d)
}

fn rng_unit(state: u64, counter: u64) -> f64 {
    let mut local = state ^ counter.wrapping_mul(0x9e3779b97f4a7c15) | 1;
    ((rng_next(&mut local) >> 11) as f64) / ((1u64 << 53) as f64)
}

fn rng_map(state: u64, counter: u64) -> Item {
    let next_name = format!("__rx_rng_next_{:x}_{}", state, counter);
    let permute_name = format!("__rx_rng_permute_{:x}_{}", state, counter);
    Item::Object(vec![
        ("number".to_string(), vec![Item::Float(rng_unit(state, counter))]),
        (
            "next".to_string(),
            vec![Item::Function(std::rc::Rc::new(FunctionValue::named(
                &next_name, 0,
            )))],
        ),
        (
            "permute".to_string(),
            vec![Item::Function(std::rc::Rc::new(FunctionValue::named(
                &permute_name, 1,
            )))],
        ),
    ])
}

fn rng_encoded_call(local: &str, args: &[Sequence]) -> XResult<Sequence> {
    let (kind, encoded) = if let Some(rest) = local.strip_prefix("__rx_rng_next_") {
        ("next", rest)
    } else if let Some(rest) = local.strip_prefix("__rx_rng_permute_") {
        ("permute", rest)
    } else {
        return Err(err("XPST0017", "unknown random-number-generator function"));
    };
    let (state_text, counter_text) = encoded
        .rsplit_once('_')
        .ok_or_else(|| err("XPST0017", "invalid random-number-generator function"))?;
    let state = u64::from_str_radix(state_text, 16)
        .map_err(|_| err("XPST0017", "invalid random-number-generator state"))?;
    let counter = counter_text
        .parse::<u64>()
        .map_err(|_| err("XPST0017", "invalid random-number-generator counter"))?;
    if kind == "next" {
        return Ok(vec![rng_map(
            state,
            counter.wrapping_add(1),
        )]);
    }
    let mut values = args.first().cloned().unwrap_or_default();
    let mut shuffle_state = state ^ counter.wrapping_mul(0x9e3779b97f4a7c15) | 1;
    for index in (1..values.len()).rev() {
        let other = (rng_next(&mut shuffle_state) % (index as u64 + 1)) as usize;
        values.swap(index, other);
    }
    Ok(values)
}

// ---------------------------------------------------------------------------
// match()/transform()
// ---------------------------------------------------------------------------

fn transform_builtin(runtime: &mut Runtime, args: &[Sequence], ctx: &EvalCtx) -> XResult<Sequence> {
    let seq = args.first().cloned().unwrap_or_default();
    let func = args.get(1).cloned().unwrap_or_default();
    let always_recurse = first(args, 2)
        .and_then(|item| match item.untyped() {
            Item::Object(properties) => object_get(properties, "always-recurse"),
            _ => None,
        })
        .and_then(|value| value.first())
        .map(Item::to_bool)
        .unwrap_or(false);
    let mut out = Vec::new();
    for item in seq {
        out.extend(transform_item(runtime, &item, &func, ctx, 0, always_recurse)?);
    }
    Ok(out)
}

fn transform_item(
    runtime: &mut Runtime,
    item: &Item,
    func: &Sequence,
    ctx: &EvalCtx,
    depth: usize,
    always_recurse: bool,
) -> XResult<Sequence> {
    if depth > 256 {
        return Err(err("XDYN0001", "transform recursion limit exceeded"));
    }
    match item {
        Item::Node(n) if n.is_element() || n.is_document() => {
            let before = vec![item.clone()];
            let result = callback_call(runtime, func, vec![before], ctx, "transform")?;
            // If the transformer returned the same node, transform its children.
            if result.len() == 1 {
                if let Item::Node(rn) = &result[0] {
                    if rn == n && n.is_element() {
                        let mut new_content: Sequence = Vec::new();
                        for child in n.children() {
                            new_content.extend(transform_item(
                                runtime,
                                &Item::Node(child),
                                func,
                                ctx,
                                depth + 1,
                                always_recurse,
                            )?);
                        }
                        // Build a replacement element with transformed content.
                        if new_content.len() == n.children().len()
                            && new_content
                                .iter()
                                .zip(n.children().iter())
                                .all(|(a, b)| matches!(a, Item::Node(an) if an == b))
                        {
                            return Ok(result);
                        }
                        // Rebuild via a temporary computed element.
                        let mut doc = crate::dom::Document::new(InputFormat::Xml, "", None);
                        let elem = doc.push_node(NodeKindTag::Element, &n.node().name, "");
                        for an in n.attr_nodes() {
                            if let Some(a) = an.attribute() {
                                doc.add_attribute(elem, &a.name, &a.value);
                            }
                        }
                        for it in &new_content {
                            match it {
                                Item::Node(cn) if cn.is_attribute() => {
                                    doc.add_attribute(elem, &cn.name(), &cn.string_value());
                                }
                                Item::Node(cn) => {
                                    crate::dom::clone_node_into(cn, &mut doc, elem);
                                }
                                other => {
                                    doc.append_text(elem, &other.string_value());
                                }
                            }
                        }
                        doc.append_child(doc.root, elem);
                        doc.finalize_order();
                        let frozen = doc.freeze();
                        return Ok(vec![Item::Node(NodeRef { doc: frozen, id: elem, attr: None })]);
                    }
                    if rn == n && n.is_document() {
                        let mut new_content: Sequence = Vec::new();
                        for child in n.children() {
                            new_content.extend(transform_item(
                                runtime,
                                &Item::Node(child),
                                func,
                                ctx,
                                depth + 1,
                                always_recurse,
                            )?);
                        }
                        if new_content.len() == n.children().len()
                            && new_content
                                .iter()
                                .zip(n.children().iter())
                                .all(|(a, b)| matches!(a, Item::Node(an) if an == b))
                        {
                            return Ok(result);
                        }
                        let mut doc = crate::dom::Document::new(InputFormat::Xml, "", None);
                        let root_id = doc.root;
                        for item in &new_content {
                            match item {
                                Item::Node(child) => {
                                    crate::dom::clone_node_into(child, &mut doc, root_id);
                                }
                                other => {
                                    doc.append_text(root_id, &other.string_value());
                                }
                            }
                        }
                        doc.finalize_order();
                        return Ok(vec![Item::Node(NodeRef::document(doc.freeze()))]);
                    }
                }
            }
            if always_recurse {
                let mut expanded = Vec::new();
                for value in &result {
                    if matches!(value, Item::Node(_)) {
                        expanded.extend(transform_item(
                            runtime,
                            value,
                            func,
                            ctx,
                            depth + 1,
                            true,
                        )?);
                    } else {
                        expanded.push(value.clone());
                    }
                }
                return Ok(expanded);
            }
            Ok(result)
        }
        other => callback_call(runtime, func, vec![vec![other.clone()]], ctx, "transform"),
    }
}
