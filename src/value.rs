//! The XDM-like value model used by the evaluator.
//!
//! Sequences are vectors of items.  Objects and arrays follow Xidel's JSONiq
//! flavour: object properties and array members hold sequences rather than
//! necessarily a single item.

use std::cmp::Ordering;
use std::rc::Rc;

use bigdecimal::BigDecimal;
use std::str::FromStr;

use crate::dom::{NodeKindTag, NodeRef};
use crate::xpath::ast::FunctionValue;

pub type Sequence = Vec<Item>;

#[derive(Clone, Debug)]
pub enum Item {
    Node(NodeRef),
    String(String),
    Bool(bool),
    Int(i64),
    Float(f64),
    Null,
    Object(Vec<(String, Sequence)>),
    Array(Vec<Sequence>),
    Function(Rc<FunctionValue>),
    /// An atomic value constructed by an explicit `xs:*` constructor.  The
    /// underlying item drives all normal evaluation; the annotation is only
    /// surfaced by `--print-type-annotations`.
    Typed(Box<Item>, String),
}

impl Item {
    pub fn node(n: NodeRef) -> Item {
        Item::Node(n)
    }

    /// Strip any explicit type annotations and return the underlying value.
    pub fn untyped(&self) -> &Item {
        match self {
            Item::Typed(inner, _) => inner.untyped(),
            other => other,
        }
    }

    pub fn annotation(&self) -> Option<&str> {
        match self {
            Item::Typed(_, annotation) => Some(annotation),
            _ => None,
        }
    }

    pub fn is_node(&self) -> bool {
        matches!(self.untyped(), Item::Node(_))
    }

    pub fn as_node(&self) -> Option<&NodeRef> {
        match self.untyped() {
            Item::Node(n) => Some(n),
            _ => None,
        }
    }

    /// XPath string-value / casting to string.
    pub fn string_value(&self) -> String {
        if let Item::Typed(inner, annotation) = self {
            if annotation == "xs:dayTimeDuration" {
                if let Some(seconds) = inner.to_number() {
                    return format_day_time_duration(seconds);
                }
            }
            if matches!(annotation.as_str(), "xs:float" | "xs:double") {
                if let Some(value) = inner.to_number() {
                    return format_xpath_float(value);
                }
            }
        }
        match self.untyped() {
            Item::Node(n) => n.string_value(),
            Item::String(s) => s.clone(),
            Item::Bool(b) => {
                if *b {
                    "true".into()
                } else {
                    "false".into()
                }
            }
            Item::Int(i) => i.to_string(),
            Item::Float(f) => format_double(*f),
            Item::Null => "null".into(),
            Item::Object(_) | Item::Array(_) => serialize_json_item(self.untyped(), true),
            Item::Function(_) => String::new(),
            Item::Typed(_, _) => unreachable!(),
        }
    }

    /// Convert to boolean for effective boolean value contexts.
    pub fn to_bool(&self) -> bool {
        if is_decimal(self) {
            return decimal_from_item(self).is_some_and(|value| value != 0);
        }
        match self.untyped() {
            Item::Node(_) => true,
            Item::String(s) => !s.is_empty(),
            Item::Bool(b) => *b,
            Item::Int(i) => *i != 0,
            Item::Float(f) => *f != 0.0 && !f.is_nan(),
            Item::Null => false,
            Item::Object(_) | Item::Array(_) => true,
            Item::Function(_) => true,
            Item::Typed(_, _) => unreachable!(),
        }
    }

    /// Numeric value if the item can be converted to a number.
    pub fn to_number(&self) -> Option<f64> {
        match self.untyped() {
            Item::Int(i) => Some(*i as f64),
            Item::Float(f) => Some(*f),
            Item::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            Item::String(s) => parse_xpath_number(s),
            Item::Node(n) => parse_xpath_number(&n.string_value()),
            Item::Null => None,
            Item::Object(_) | Item::Array(_) | Item::Function(_) => None,
            Item::Typed(_, _) => unreachable!(),
        }
    }

    pub fn to_i64(&self) -> Option<i64> {
        match self.untyped() {
            Item::Int(i) => Some(*i),
            Item::Float(f) => {
                if f.is_finite() {
                    Some(*f as i64)
                } else {
                    None
                }
            }
            Item::Bool(b) => Some(if *b { 1 } else { 0 }),
            Item::String(s) => s.trim().parse::<i64>().ok().or_else(|| {
                s.trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|f| f.is_finite())
                    .map(|f| f as i64)
            }),
            Item::Node(n) => n.string_value().trim().parse::<i64>().ok().or_else(|| {
                n.string_value()
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|f| f.is_finite())
                    .map(|f| f as i64)
            }),
            _ => None,
        }
    }

    pub fn type_name(&self) -> &str {
        if let Some(annotation) = self.annotation() {
            return annotation;
        }
        match self {
            Item::Node(n) => {
                if n.is_attribute() {
                    "attribute()"
                } else {
                    match n.node().kind {
                        NodeKindTag::Document => "document-node()",
                        NodeKindTag::Element => "element()",
                        NodeKindTag::Text => "text()",
                        NodeKindTag::Comment => "comment()",
                        NodeKindTag::ProcessingInstruction => "processing-instruction()",
                        NodeKindTag::Doctype => "document-node()",
                    }
                }
            }
            Item::String(_) => "xs:string",
            Item::Bool(_) => "xs:boolean",
            Item::Int(_) => "xs:integer",
            Item::Float(_) => "xs:double",
            Item::Null => "jn:null",
            Item::Object(_) => "object",
            Item::Array(_) => "array",
            Item::Function(_) => "function",
            Item::Typed(_, _) => unreachable!(),
        }
    }
}

pub fn parse_xpath_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if t.eq_ignore_ascii_case("nan") {
        return Some(f64::NAN);
    }
    if t.eq_ignore_ascii_case("inf") || t.eq_ignore_ascii_case("+inf") || t.eq_ignore_ascii_case("infinity") {
        return Some(f64::INFINITY);
    }
    if t.eq_ignore_ascii_case("-inf") || t.eq_ignore_ascii_case("-infinity") {
        return Some(f64::NEG_INFINITY);
    }
    t.parse::<f64>().ok()
}

pub fn format_double(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f.is_sign_negative() {
            "-INF".into()
        } else {
            "INF".into()
        };
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    if f.fract() == 0.0 && f.abs() < 1e15 {
        return format!("{}", f as i64);
    }
    // Rust's Display is close to the XPath canonical representation for
    // ordinary values; add a leading zero for values like .5.
    let s = format!("{}", f);
    if let Some(rest) = s.strip_prefix("0.") {
        format!("0.{}", rest)
    } else {
        s
    }
}

/// Canonical-ish lexical form used when casting xs:double/xs:float to string.
pub fn format_xpath_float(f: f64) -> String {
    if !f.is_finite() || f == 0.0 {
        return format_double(f);
    }
    let magnitude = f.abs();
    if magnitude >= 1_000_000.0 || magnitude < 0.000001 {
        let scientific = format!("{:E}", f);
        if let Some((mantissa, exponent)) = scientific.split_once('E') {
            if mantissa.contains('.') {
                return scientific;
            }
            return format!("{}.0E{}", mantissa, exponent);
        }
    }
    format_double(f)
}

/// Parse an exact XPath decimal value and retain its `xs:decimal` annotation.
pub fn decimal_from_lexical(text: &str) -> Option<Item> {
    if text.contains(['e', 'E']) {
        return None;
    }
    let value = BigDecimal::from_str(text.trim()).ok()?;
    Some(decimal_item(value))
}

pub fn decimal_item(value: BigDecimal) -> Item {
    Item::Typed(
        Box::new(Item::String(value.normalized().to_string())),
        "xs:decimal-literal".to_string(),
    )
}

pub fn is_decimal(item: &Item) -> bool {
    matches!(item.annotation(), Some("xs:decimal" | "xs:decimal-literal"))
}

/// Numeric promotion to decimal for an integer or an already-decimal value.
/// Floating-point operands intentionally do not convert to decimal.
pub fn decimal_from_item(item: &Item) -> Option<BigDecimal> {
    if is_decimal(item) {
        return BigDecimal::from_str(item.untyped().string_value().trim()).ok();
    }
    match item.untyped() {
        Item::Int(value) => Some(BigDecimal::from(*value)),
        _ => None,
    }
}

/// Canonical XSD lexical form for a dayTimeDuration represented as seconds.
pub fn format_day_time_duration(seconds: f64) -> String {
    if seconds == 0.0 || !seconds.is_finite() {
        return "PT0S".to_string();
    }
    let negative = seconds < 0.0;
    let total_micros = (seconds.abs() * 1_000_000.0).round() as i128;
    let days = total_micros / 86_400_000_000;
    let remainder = total_micros % 86_400_000_000;
    let hours = remainder / 3_600_000_000;
    let remainder = remainder % 3_600_000_000;
    let minutes = remainder / 60_000_000;
    let micros = remainder % 60_000_000;
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    out.push('P');
    if days > 0 {
        out.push_str(&format!("{}D", days));
    }
    let has_time = hours > 0 || minutes > 0 || micros > 0 || days == 0;
    if has_time {
        out.push('T');
        if hours > 0 {
            out.push_str(&format!("{}H", hours));
        }
        if minutes > 0 {
            out.push_str(&format!("{}M", minutes));
        }
        if micros > 0 || (hours == 0 && minutes == 0) {
            if micros == 0 {
                out.push_str("0S");
            } else {
                let whole = micros / 1_000_000;
                let fraction = micros % 1_000_000;
                if fraction == 0 {
                    out.push_str(&format!("{}S", whole));
                } else {
                    let frac = format!("{:06}", fraction);
                    out.push_str(&format!("{}.{}S", whole, frac.trim_end_matches('0')));
                }
            }
        }
    }
    out
}

pub fn format_number(n: &Item) -> String {
    match n {
        Item::Int(i) => i.to_string(),
        Item::Float(f) => format_double(*f),
        _ => n.string_value(),
    }
}

pub fn format_double_precision(f: f64) -> String {
    if f.fract() == 0.0 && f.is_finite() {
        format!("{}", f as i64)
    } else {
        format_double(f)
    }
}

/// Internal marker range used to carry raw file bytes through the string-based
/// output pipeline.  Valid UTF-8 segments stay normal text; only invalid bytes
/// are represented by private-use code points.  `file:read-text` without an
/// explicit encoding must preserve bytes exactly, as upstream's raw byte string
/// values do.
const RAW_OUTPUT_BASE: u32 = 0x10_0000;

pub fn bytes_to_output_string(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut index = 0usize;
    while index < bytes.len() {
        match std::str::from_utf8(&bytes[index..]) {
            Ok(text) => {
                out.push_str(text);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if valid > 0 {
                    if let Ok(text) = std::str::from_utf8(&bytes[index..index + valid]) {
                        out.push_str(text);
                    }
                    index += valid;
                }
                let invalid = error
                    .error_len()
                    .unwrap_or_else(|| bytes.len().saturating_sub(index));
                for byte in &bytes[index..index + invalid] {
                    if let Some(ch) = char::from_u32(RAW_OUTPUT_BASE + *byte as u32) {
                        out.push(ch);
                    }
                }
                index += invalid;
            }
        }
    }
    out
}

pub fn output_string_to_bytes(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for ch in text.chars() {
        let code = ch as u32;
        if (RAW_OUTPUT_BASE..RAW_OUTPUT_BASE + 256).contains(&code) {
            out.push((code - RAW_OUTPUT_BASE) as u8);
        } else {
            let mut buffer = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
        }
    }
    out
}

/// Effective boolean value of a sequence.
pub fn ebv(seq: &[Item]) -> bool {
    match seq.len() {
        0 => false,
        _ => {
            if seq.len() == 1 {
                seq[0].to_bool()
            } else {
                // multiple items: true unless the first item is a node (still true)
                true
            }
        }
    }
}

pub fn singleton(seq: Sequence) -> Option<Item> {
    if seq.len() == 1 {
        seq.into_iter().next()
    } else {
        None
    }
}

/// Convert an Item to a sequence (most items are already singletons).
pub fn one(item: Item) -> Sequence {
    vec![item]
}

// ---------------------------------------------------------------------------
// JSON conversion
// ---------------------------------------------------------------------------

pub fn item_to_json(item: &Item) -> serde_json::Value {
    match item {
        Item::Typed(inner, annotation) if annotation == "xs:decimal" || annotation == "xs:decimal-literal" => {
            BigDecimal::from_str(inner.string_value().trim())
                .ok()
                .and_then(|value| value.to_string().parse::<f64>().ok())
                .and_then(serde_json::Number::from_f64)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null)
        }
        Item::Typed(inner, _) => item_to_json(inner),
        Item::Node(n) => serde_json::Value::String(n.string_value()),
        Item::String(s) => serde_json::Value::String(s.clone()),
        Item::Bool(b) => serde_json::Value::Bool(*b),
        Item::Int(i) => serde_json::Value::Number((*i).into()),
        Item::Float(f) => serde_json::Number::from_f64(*f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Item::Null => serde_json::Value::Null,
        Item::Object(props) => {
            let mut map = serde_json::Map::new();
            for (k, v) in props {
                map.insert(k.clone(), sequence_to_json(v));
            }
            serde_json::Value::Object(map)
        }
        Item::Array(members) => {
            let mut arr = Vec::with_capacity(members.len());
            for m in members {
                arr.push(if m.len() == 1 {
                    item_to_json(&m[0])
                } else if m.is_empty() {
                    serde_json::Value::Null
                } else {
                    serde_json::Value::Array(m.iter().map(item_to_json).collect())
                });
            }
            serde_json::Value::Array(arr)
        }
        Item::Function(_) => serde_json::Value::Null,
    }
}

pub fn sequence_to_json(seq: &Sequence) -> serde_json::Value {
    match seq.len() {
        0 => serde_json::Value::Null,
        1 => item_to_json(&seq[0]),
        _ => serde_json::Value::Array(seq.iter().map(item_to_json).collect()),
    }
}

pub fn json_to_item(v: &serde_json::Value) -> Item {
    match v {
        serde_json::Value::Null => Item::Null,
        serde_json::Value::Bool(b) => Item::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Item::Int(i)
            } else if let Some(u) = n.as_u64() {
                if u <= i64::MAX as u64 {
                    Item::Int(u as i64)
                } else {
                    Item::Float(u as f64)
                }
            } else {
                Item::Float(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        serde_json::Value::String(s) => Item::String(s.clone()),
        serde_json::Value::Array(arr) => {
            Item::Array(arr.iter().map(|v| vec![json_to_item(v)]).collect())
        }
        serde_json::Value::Object(map) => {
            let mut props = Vec::new();
            for (k, v) in map {
                props.push((k.clone(), vec![json_to_item(v)]));
            }
            Item::Object(props)
        }
    }
}

/// Consuming variant used by the input pipeline. It moves strings and keys
/// out of serde_json's tree instead of cloning every field.
pub fn json_to_item_owned(v: serde_json::Value) -> Item {
    match v {
        serde_json::Value::Null => Item::Null,
        serde_json::Value::Bool(b) => Item::Bool(b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Item::Int(i)
            } else if let Some(u) = n.as_u64() {
                if u <= i64::MAX as u64 {
                    Item::Int(u as i64)
                } else {
                    Item::Float(u as f64)
                }
            } else {
                Item::Float(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        serde_json::Value::String(s) => Item::String(s),
        serde_json::Value::Array(arr) => Item::Array(
            arr.into_iter()
                .map(|v| vec![json_to_item_owned(v)])
                .collect(),
        ),
        serde_json::Value::Object(map) => Item::Object(
            map.into_iter()
                .map(|(k, v)| (k, vec![json_to_item_owned(v)]))
                .collect(),
        ),
    }
}

/// Convert parsed JSON to the unified JSONiq value model used by Xidel.
/// JSON `null` becomes the empty sequence (so `count($json(1))` is 0 for the
/// first element of `[null, ...]`); explicit `jn:null()` remains an item.
pub fn json_to_sequence(v: &serde_json::Value) -> Sequence {
    match v {
        serde_json::Value::Null => Vec::new(),
        serde_json::Value::Bool(b) => vec![Item::Bool(*b)],
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                vec![Item::Int(i)]
            } else if let Some(u) = n.as_u64() {
                if u <= i64::MAX as u64 {
                    vec![Item::Int(u as i64)]
                } else {
                    vec![Item::Float(u as f64)]
                }
            } else {
                vec![Item::Float(n.as_f64().unwrap_or(f64::NAN))]
            }
        }
        serde_json::Value::String(s) => vec![Item::String(s.clone())],
        serde_json::Value::Array(arr) => {
            vec![Item::Array(arr.iter().map(json_to_sequence).collect())]
        }
        serde_json::Value::Object(map) => {
            let mut props = Vec::new();
            for (k, val) in map {
                props.push((k.clone(), json_to_sequence(val)));
            }
            vec![Item::Object(props)]
        }
    }
}

/// Consuming unified-model conversion for freshly parsed input.
pub fn json_to_sequence_owned(v: serde_json::Value) -> Sequence {
    match v {
        serde_json::Value::Null => Vec::new(),
        serde_json::Value::Bool(b) => vec![Item::Bool(b)],
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                vec![Item::Int(i)]
            } else if let Some(u) = n.as_u64() {
                if u <= i64::MAX as u64 {
                    vec![Item::Int(u as i64)]
                } else {
                    vec![Item::Float(u as f64)]
                }
            } else {
                vec![Item::Float(n.as_f64().unwrap_or(f64::NAN))]
            }
        }
        serde_json::Value::String(s) => vec![Item::String(s)],
        serde_json::Value::Array(arr) => {
            vec![Item::Array(arr.into_iter().map(json_to_sequence_owned).collect())]
        }
        serde_json::Value::Object(map) => {
            vec![Item::Object(
                map.into_iter()
                    .map(|(k, v)| (k, json_to_sequence_owned(v)))
                    .collect(),
            )]
        }
    }
}

pub fn serialize_json_item(item: &Item, compact: bool) -> String {
    let v = item_to_json(item);
    if compact {
        serde_json::to_string(&v).unwrap_or_else(|_| "null".into())
    } else {
        serde_json::to_string_pretty(&v).unwrap_or_else(|_| "null".into())
    }
}

pub fn serialize_json_sequence(seq: &Sequence, compact: bool) -> String {
    let v = sequence_to_json(seq);
    if compact {
        serde_json::to_string(&v).unwrap_or_else(|_| "null".into())
    } else {
        serde_json::to_string_pretty(&v).unwrap_or_else(|_| "null".into())
    }
}

// ---------------------------------------------------------------------------
// Comparison and equality
// ---------------------------------------------------------------------------

fn natural_segments(s: &str) -> Vec<(bool, String)> {
    // (is_number, lowercased segment)
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_num = false;
    for ch in s.chars() {
        let is_num = ch.is_ascii_digit();
        if cur.is_empty() {
            cur_num = is_num;
            cur.push(ch);
        } else if is_num == cur_num {
            cur.push(ch);
        } else {
            out.push((cur_num, cur.to_lowercase()));
            cur.clear();
            cur_num = is_num;
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push((cur_num, cur.to_lowercase()));
    }
    out
}

/// Xidel's case-insensitive natural ("clever") string comparison.
pub fn clever_compare(a: &str, b: &str) -> Ordering {
    let sa = natural_segments(a);
    let sb = natural_segments(b);
    for (x, y) in sa.iter().zip(sb.iter()) {
        let ord = match (x.0, y.0) {
            (true, true) => {
                let xa = x.1.trim_start_matches('0');
                let ya = y.1.trim_start_matches('0');
                xa.len().cmp(&ya.len()).then(xa.cmp(ya))
            }
            _ => x.1.cmp(&y.1),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    sa.len().cmp(&sb.len())
}

fn cmp_numbers(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

/// Implementation of XPath value comparison between two items.  The Xidel
/// dialect is weakly typed and compares many strings numerically; this is
/// controlled by the caller for cases where strictness matters.
pub fn compare_items(a: &Item, b: &Item) -> Ordering {
    if let (Some(left), Some(right)) = (decimal_from_item(a), decimal_from_item(b)) {
        return left.cmp(&right);
    }
    let a = a.untyped();
    let b = b.untyped();
    match (a, b) {
        (Item::Bool(x), Item::Bool(y)) => x.cmp(y),
        (Item::Int(x), Item::Int(y)) => x.cmp(y),
        (Item::Int(x), Item::Float(y)) => cmp_numbers(*x as f64, *y),
        (Item::Float(x), Item::Int(y)) => cmp_numbers(*x, *y as f64),
        (Item::Float(x), Item::Float(y)) => cmp_numbers(*x, *y),
        (Item::Null, Item::Null) => Ordering::Equal,
        (Item::Null, _) => Ordering::Less,
        (_, Item::Null) => Ordering::Greater,
        (Item::Node(_), Item::Node(_)) => clever_compare(&a.string_value(), &b.string_value()),
        (Item::Node(_), Item::String(_)) | (Item::String(_), Item::Node(_)) => {
            let sa = a.string_value();
            let sb = b.string_value();
            // Try numeric comparison when both look numeric.
            if let (Some(x), Some(y)) = (parse_xpath_number(&sa), parse_xpath_number(&sb)) {
                let o = cmp_numbers(x, y);
                if o != Ordering::Equal {
                    return o;
                }
            }
            clever_compare(&sa, &sb)
        }
        (Item::String(sa), Item::String(sb)) => {
            if let (Some(x), Some(y)) = (parse_xpath_number(sa), parse_xpath_number(sb)) {
                let o = cmp_numbers(x, y);
                if o != Ordering::Equal {
                    return o;
                }
            }
            clever_compare(sa, sb)
        }
        (Item::String(s), Item::Bool(b)) | (Item::Bool(b), Item::String(s)) => {
            let bb = matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1");
            let ordering = bb.cmp(b);
            if matches!(a, Item::String(_)) {
                ordering
            } else {
                ordering.reverse()
            }
        }
        (Item::String(s), Item::Int(i)) => cmp_numbers(parse_xpath_number(s).unwrap_or(f64::NAN), *i as f64),
        (Item::String(s), Item::Float(f)) => cmp_numbers(parse_xpath_number(s).unwrap_or(f64::NAN), *f),
        (Item::Int(i), Item::String(s)) => cmp_numbers(*i as f64, parse_xpath_number(s).unwrap_or(f64::NAN)),
        (Item::Float(f), Item::String(s)) => cmp_numbers(*f, parse_xpath_number(s).unwrap_or(f64::NAN)),
        (Item::Bool(b), Item::Int(i)) => (*b as i64).cmp(i),
        (Item::Int(i), Item::Bool(b)) => i.cmp(&(*b as i64)),
        (Item::Bool(b), Item::Float(f)) => cmp_numbers(if *b { 1.0 } else { 0.0 }, *f),
        (Item::Float(f), Item::Bool(b)) => cmp_numbers(*f, if *b { 1.0 } else { 0.0 }),
        _ => clever_compare(&a.string_value(), &b.string_value()),
    }
}

pub fn compare_with_operator(a: &Item, b: &Item, op: &str) -> bool {
    let ord = compare_items(a, b);
    match op {
        "=" | "eq" => ord == Ordering::Equal,
        "!=" | "ne" => ord != Ordering::Equal,
        "<" | "lt" => ord == Ordering::Less,
        "<=" | "le" => ord != Ordering::Greater,
        ">" | "gt" => ord == Ordering::Greater,
        ">=" | "ge" => ord != Ordering::Less,
        _ => false,
    }
}

pub fn deep_equal(a: &Item, b: &Item) -> bool {
    if let (Some(left), Some(right)) = (decimal_from_item(a), decimal_from_item(b)) {
        return left == right;
    }
    let a = a.untyped();
    let b = b.untyped();
    match (a, b) {
        (Item::Node(x), Item::Node(y)) => {
            if x == y {
                return true;
            }
            if x.doc.seq == y.doc.seq {
                return false;
            }
            x.outer_xml() == y.outer_xml()
        }
        (Item::String(x), Item::String(y)) => x == y,
        (Item::Bool(x), Item::Bool(y)) => x == y,
        (Item::Int(x), Item::Int(y)) => x == y,
        (Item::Int(x), Item::Float(y)) => (*x as f64) == *y,
        (Item::Float(x), Item::Int(y)) => *x == (*y as f64),
        (Item::Float(x), Item::Float(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Item::Null, Item::Null) => true,
        (Item::Object(x), Item::Object(y)) => {
            if x.len() != y.len() {
                return false;
            }
            for (k, v) in x {
                match y.iter().find(|(k2, _)| k2 == k) {
                    Some((_, v2)) => {
                        if !deep_equal_sequences(v, v2) {
                            return false;
                        }
                    }
                    None => return false,
                }
            }
            true
        }
        (Item::Array(x), Item::Array(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|(a, b)| deep_equal_sequences(a, b))
        }
        _ => false,
    }
}

pub fn deep_equal_sequences(a: &Sequence, b: &Sequence) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| deep_equal(x, y))
}

/// Object property lookup.
pub fn object_get<'a>(props: &'a [(String, Sequence)], key: &str) -> Option<&'a Sequence> {
    props.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

pub fn object_get_ci<'a>(props: &'a [(String, Sequence)], key: &str) -> Option<&'a Sequence> {
    props
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
}

pub fn object_set(props: &mut Vec<(String, Sequence)>, key: &str, value: Sequence) {
    if let Some((_, v)) = props.iter_mut().find(|(k, _)| k == key) {
        *v = value;
    } else {
        props.push((key.to_string(), value));
    }
}

pub fn object_remove(props: &mut Vec<(String, Sequence)>, key: &str) {
    props.retain(|(k, _)| k != key);
}

/// Convert a node to an atomic item for atomization.
/// JSONiq-compatible dynamic string conversion used by `||`, `join` and
/// `string-join`. Objects have an empty string value in JSONiq/deprecated
/// modes and are rejected in standard/unified modes; arrays recursively join
/// their members with the requested separator.
pub fn json_joined_string(
    seq: &Sequence,
    sep: &str,
    allow_json: bool,
) -> Result<String, String> {
    fn item_joined(item: &Item, sep: &str, allow_json: bool) -> Result<String, String> {
        match item {
            Item::Object(_) => {
                if allow_json {
                    Ok(String::new())
                } else {
                    Err("object cannot be implicitly converted to a string".into())
                }
            }
            Item::Array(members) => {
                let mut parts = Vec::with_capacity(members.len());
                for member in members {
                    parts.push(json_joined_string(member, sep, allow_json)?);
                }
                Ok(parts.join(sep))
            }
            Item::Null => Ok("null".into()),
            Item::Function(_) => Ok(String::new()),
            other => Ok(other.string_value()),
        }
    }
    let mut parts = Vec::with_capacity(seq.len());
    for item in seq {
        parts.push(item_joined(item, sep, allow_json)?);
    }
    Ok(parts.join(sep))
}

pub fn atomize(seq: &Sequence) -> Result<Sequence, String> {
    let mut out = Vec::new();
    for it in seq {
        match it {
            Item::Node(n) => {
                out.push(Item::String(n.string_value()));
            }
            Item::Array(members) => {
                for m in members {
                    out.extend(atomize(m)?);
                }
            }
            Item::Object(props) => {
                for (_, v) in props {
                    out.extend(atomize(v)?);
                }
            }
            Item::Function(_) => return Err("XPTY0004: cannot atomize a function".into()),
            other => out.push(other.clone()),
        }
    }
    Ok(out)
}

pub fn item_type_annotation(item: &Item) -> String {
    match item {
        Item::Node(n) => {
            if n.is_attribute() {
                "attribute".into()
            } else {
                n.local_name()
            }
        }
        Item::String(_) => "string".into(),
        Item::Bool(_) => "boolean".into(),
        Item::Int(_) => "integer".into(),
        Item::Float(_) => "double".into(),
        Item::Null => "null".into(),
        Item::Object(_) => "object".into(),
        Item::Array(_) => "array".into(),
        Item::Function(_) => "function".into(),
        Item::Typed(_, annotation) => annotation.clone(),
    }
}
