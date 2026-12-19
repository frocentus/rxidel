//! Output formatting: adhoc, xml, html, xml-wrapped, json-wrapped, bash, cmd.

use serde_json::Value as Json;

use crate::dom::{escape_text, NodeRef};
use crate::pattern::PatEvent;
use crate::value::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Adhoc,
    Xml,
    Html,
    XmlWrapped,
    JsonWrapped,
    Bash,
    Cmd,
}

impl OutputFormat {
    pub fn parse(s: &str) -> Option<OutputFormat> {
        Some(match s.to_ascii_lowercase().as_str() {
            "adhoc" | "default" | "text" | "plain" => OutputFormat::Adhoc,
            "xml" => OutputFormat::Xml,
            "html" => OutputFormat::Html,
            "xml-wrapped" | "xmlwrapped" => OutputFormat::XmlWrapped,
            "json-wrapped" | "jsonwrapped" | "json" => OutputFormat::JsonWrapped,
            "bash" | "sh" | "shell" => OutputFormat::Bash,
            "cmd" | "batch" | "bat" => OutputFormat::Cmd,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeFormat {
    Text,
    Xml,
    Html,
}

impl NodeFormat {
    pub fn parse(s: &str) -> Option<NodeFormat> {
        Some(match s.to_ascii_lowercase().as_str() {
            "text" | "string" | "raw" => NodeFormat::Text,
            "xml" => NodeFormat::Xml,
            "html" => NodeFormat::Html,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct OutputOptions {
    pub format: OutputFormat,
    pub node_format: NodeFormat,
    pub node_format_explicit: bool,
    pub indent_nodes: bool,
    pub indent_width: usize,
    pub print_type_annotations: bool,
    pub hide_variable_names: bool,
    pub separator: String,
    pub header: Option<String>,
    pub footer: Option<String>,
    pub declaration: Option<String>,
    pub json_compact: bool,
    pub default_variable_name: String,
    pub color: String,
    pub output_encoding: Option<String>,
    pub print_variables: String,
}

impl Default for OutputOptions {
    fn default() -> Self {
        OutputOptions {
            format: OutputFormat::Adhoc,
            node_format: NodeFormat::Text,
            node_format_explicit: false,
            indent_nodes: false,
            indent_width: 2,
            print_type_annotations: false,
            hide_variable_names: false,
            separator: "\n".into(),
            header: None,
            footer: None,
            declaration: None,
            json_compact: false,
            default_variable_name: "result".into(),
            color: "auto".into(),
            output_encoding: None,
            print_variables: "condensed-log".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Record {
    /// Events in evaluation order: assignments and unnamed result values.
    pub events: Vec<PatEvent>,
    /// True for context-free expressions with no input data.
    pub synthetic: bool,
    /// True when the record came from a pattern/template extraction.
    pub is_pattern: bool,
    /// URL or local path of the page that produced this record, when known.
    pub source: Option<String>,
}

impl Record {
    pub fn has_any(&self) -> bool {
        !self.events.is_empty()
    }
}

pub fn render(records: &[Record], opts: &OutputOptions) -> String {
    let final_records;
    let records = if opts.print_variables == "final" {
        final_records = final_variable_records(records);
        final_records.as_slice()
    } else {
        records
    };
    match opts.format {
        OutputFormat::Adhoc => render_adhoc(records, opts),
        OutputFormat::Xml => render_raw_xml(records, opts, false),
        OutputFormat::Html => render_raw_xml(records, opts, true),
        OutputFormat::XmlWrapped => render_xml_wrapped(records, opts),
        OutputFormat::JsonWrapped => render_json_wrapped(records, opts),
        OutputFormat::Bash => render_bash(records, opts),
        OutputFormat::Cmd => render_cmd(records, opts),
    }
}

/// `--print-variables=final` suppresses earlier assignments to a variable in
/// each record and keeps only its last value, at the position of that last
/// assignment. Unnamed values are never filtered.
fn final_variable_records(records: &[Record]) -> Vec<Record> {
    records
        .iter()
        .map(|record| {
            let mut seen = std::collections::HashSet::new();
            let mut kept = Vec::new();
            for event in record.events.iter().rev() {
                match event {
                    PatEvent::Assign(name, _) if !seen.insert(name.clone()) => {}
                    _ => kept.push(event.clone()),
                }
            }
            kept.reverse();
            Record {
                events: kept,
                ..record.clone()
            }
        })
        .collect()
}

/// Render output to bytes, restoring raw file bytes carried through the
/// otherwise UTF-8 string-based renderers.
pub fn render_bytes(records: &[Record], opts: &OutputOptions) -> Vec<u8> {
    let text = render(records, opts);
    let label = opts
        .output_encoding
        .as_deref()
        .unwrap_or("utf-8")
        .trim()
        .to_ascii_lowercase();
    match label.as_str() {
        "utf-16le" | "utf16le" | "utf-16" => encode_utf16_output(&text, true),
        "utf-16be" | "utf16be" => encode_utf16_output(&text, false),
        "latin1" | "latin-1" | "iso-8859-1" | "iso8859-1" => encode_single_byte_output(&text, false),
        "oem" | "windows-1252" | "cp1252" => encode_single_byte_output(&text, true),
        _ => output_string_to_bytes(&text),
    }
}

fn raw_output_byte(ch: char) -> Option<u8> {
    let code = ch as u32;
    (0x10_0000..0x10_0100)
        .contains(&code)
        .then(|| (code - 0x10_0000) as u8)
}

fn encode_utf16_output(text: &str, little_endian: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 2);
    for ch in text.chars() {
        let mut units = [0u16; 2];
        let encoded: &[u16] = if let Some(byte) = raw_output_byte(ch) {
            units[0] = byte as u16;
            &units[..1]
        } else {
            ch.encode_utf16(&mut units)
        };
        for unit in encoded {
            let bytes = if little_endian {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            };
            out.extend_from_slice(&bytes);
        }
    }
    out
}

fn encode_single_byte_output(text: &str, windows_1252: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        if let Some(byte) = raw_output_byte(ch) {
            out.push(byte);
            continue;
        }
        if windows_1252 {
            let mut buffer = [0u8; 4];
            let (encoded, _, _) = encoding_rs::WINDOWS_1252.encode(ch.encode_utf8(&mut buffer));
            out.extend_from_slice(&encoded);
        } else if (ch as u32) <= 0xFF {
            out.push(ch as u8);
        } else {
            out.push(b'?');
        }
    }
    out
}

fn default_xml_declaration() -> &'static str {
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>"
}

fn declaration(opts: &OutputOptions, html: bool) -> String {
    match &opts.declaration {
        Some(d) => d.clone(),
        None => {
            if html {
                "<!DOCTYPE html>".to_string()
            } else {
                let encoding = opts
                    .output_encoding
                    .as_deref()
                    .map(str::trim)
                    .filter(|label| !label.is_empty());
                match encoding.map(|label| label.to_ascii_lowercase()).as_deref() {
                    None | Some("utf-8") | Some("utf8") | Some("input") => {
                        default_xml_declaration().to_string()
                    }
                    Some("utf-16le") | Some("utf16le") | Some("utf-16") => {
                        "<?xml version=\"1.0\" encoding=\"UTF-16LE\"?>".to_string()
                    }
                    Some("utf-16be") | Some("utf16be") => {
                        "<?xml version=\"1.0\" encoding=\"UTF-16BE\"?>".to_string()
                    }
                    Some("latin1") | Some("latin-1") | Some("iso-8859-1") | Some("iso8859-1") => {
                        "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>".to_string()
                    }
                    _ => default_xml_declaration().to_string(),
                }
            }
        }
    }
}

pub fn render_node_value(n: &NodeRef, fmt: NodeFormat) -> String {
    match fmt {
        NodeFormat::Text => n.string_value(),
        NodeFormat::Xml => n.outer_xml(),
        NodeFormat::Html => n.outer_html(),
    }
}

fn indent_str(width: usize, depth: usize) -> String {
    " ".repeat(width.saturating_mul(depth))
}

fn open_tag(n: &NodeRef) -> String {
    let mut out = String::new();
    out.push('<');
    out.push_str(&n.node().name);
    for a in n.attr_nodes() {
        if let Some(at) = a.attribute() {
            out.push(' ');
            out.push_str(&at.name);
            out.push_str("=\"");
            out.push_str(&crate::dom::escape_attr(&at.value));
            out.push('"');
        }
    }
    out.push('>');
    out
}

fn pretty_xml_node(n: &NodeRef, depth: usize, width: usize, out: &mut String) {
    if !n.is_element() {
        if n.is_text() {
            if !n.node().value.trim().is_empty() {
                out.push_str(&escape_text(&n.node().value));
            }
        } else if n.is_comment() {
            out.push_str("<!--");
            out.push_str(&n.node().value);
            out.push_str("-->");
        } else if n.is_pi() {
            out.push_str("<?");
            out.push_str(&n.node().name);
            if !n.node().value.is_empty() {
                out.push(' ');
                out.push_str(&n.node().value);
            }
            out.push_str("?>");
        } else if n.is_document() {
            for c in n.children() {
                if c.is_doctype() {
                    continue;
                }
                pretty_xml_node(&c, depth, width, out);
            }
        }
        return;
    }
    let children: Vec<NodeRef> = n
        .children()
        .into_iter()
        .filter(|c| !(c.is_text() && c.node().value.trim().is_empty()))
        .collect();
    let has_element_child = children.iter().any(|c| c.is_element());
    if !has_element_child {
        out.push_str(&n.outer_xml());
        return;
    }
    out.push_str(&open_tag(n));
    out.push('\n');
    for c in children {
        if c.is_element() || c.is_comment() || c.is_pi() {
            out.push_str(&indent_str(width, depth + 1));
            pretty_xml_node(&c, depth + 1, width, out);
            out.push('\n');
        } else if c.is_text() {
            out.push_str(&indent_str(width, depth + 1));
            out.push_str(&escape_text(&c.node().value));
            out.push('\n');
        }
    }
    out.push_str(&indent_str(width, depth));
    out.push_str("</");
    out.push_str(&n.node().name);
    out.push('>');
}

fn is_void_html_tag(local: &str) -> bool {
    matches!(
        local,
        "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta"
            | "param" | "source" | "track" | "wbr"
    )
}

fn is_inline_html_tag(local: &str) -> bool {
    matches!(
        local,
        "a" | "abbr" | "b" | "bdi" | "bdo" | "br" | "button" | "cite" | "code" | "data" | "del"
            | "dfn" | "em" | "i" | "img" | "input" | "ins" | "kbd" | "label" | "mark" | "q" | "s"
            | "samp" | "select" | "small" | "span" | "strong" | "sub" | "sup" | "time" | "u"
            | "var" | "wbr"
    )
}

fn pretty_html_node(n: &NodeRef, depth: usize, width: usize) -> String {
    if n.is_text() {
        return escape_text(&n.node().value);
    }
    if n.is_comment() {
        return format!("<!--{}-->", n.node().value);
    }
    if n.is_document() {
        let mut out = String::new();
        for c in n.children() {
            if c.is_doctype() {
                continue;
            }
            if c.is_text() && c.node().value.trim().is_empty() {
                continue;
            }
            out.push_str(&pretty_html_node(&c, depth, width));
        }
        return out;
    }
    if !n.is_element() {
        return n.outer_html();
    }
    let local = n.local_name().to_ascii_lowercase();
    if !n.is_element() {
        return String::new();
    }
    let open = open_tag(n);
    if is_void_html_tag(&local) {
        return open;
    }
    let children: Vec<NodeRef> = n
        .children()
        .into_iter()
        .filter(|c| !(c.is_text() && c.node().value.trim().is_empty()))
        .collect();
    if children.is_empty() {
        return format!("{}</{}>", open, n.node().name);
    }
    let mut out = open;
    let mut any_block = false;
    let mut last_was_block = false;
    for c in children {
        if c.is_text() {
            out.push_str(&escape_text(&c.node().value));
            last_was_block = false;
            continue;
        }
        if !c.is_element() {
            out.push_str(&pretty_html_node(&c, depth + 1, width));
            last_was_block = false;
            continue;
        }
        let child_local = c.local_name().to_ascii_lowercase();
        if is_inline_html_tag(&child_local) {
            if last_was_block {
                out.push('\n');
                out.push_str(&indent_str(width, depth + 1));
            }
            out.push_str(&c.outer_html());
            last_was_block = false;
        } else {
            out.push('\n');
            out.push_str(&indent_str(width, depth + 1));
            out.push_str(&pretty_html_node(&c, depth + 1, width));
            any_block = true;
            last_was_block = true;
        }
    }
    if any_block || last_was_block {
        out.push('\n');
        out.push_str(&indent_str(width, depth));
    }
    out.push_str("</");
    out.push_str(&n.node().name);
    out.push('>');
    out
}

fn render_node_with_format(n: &NodeRef, fmt: NodeFormat, opts: &OutputOptions) -> String {
    if !opts.indent_nodes {
        return render_node_value(n, fmt);
    }
    match fmt {
        NodeFormat::Text => n.string_value(),
        NodeFormat::Xml => {
            let mut out = String::new();
            if n.is_document() {
                let children: Vec<NodeRef> = n
                    .children()
                    .into_iter()
                    .filter(|c| c.is_element() || c.is_comment() || c.is_pi())
                    .collect();
                for (i, c) in children.iter().enumerate() {
                    if i > 0 {
                        out.push('\n');
                    }
                    pretty_xml_node(c, 0, opts.indent_width, &mut out);
                }
            } else {
                pretty_xml_node(n, 0, opts.indent_width, &mut out);
            }
            out
        }
        NodeFormat::Html => pretty_html_node(n, 0, opts.indent_width),
    }
}

fn render_node_adhoc(n: &NodeRef, opts: &OutputOptions) -> String {
    let mut s = render_node_with_format(n, opts.node_format, opts);
    if opts.format == OutputFormat::Adhoc
        && opts.node_format_explicit
        && opts.node_format == NodeFormat::Xml
    {
        if let Some(decl) = &opts.declaration {
            if opts.indent_nodes {
                s = format!("{}\n{}", decl, s);
            } else {
                s = format!("{}{}", decl, s);
            }
        }
    }
    s
}

fn node_format_for_values(opts: &OutputOptions) -> NodeFormat {
    if opts.node_format_explicit {
        opts.node_format
    } else {
        NodeFormat::Text
    }
}

fn node_format_for_raw(opts: &OutputOptions, html: bool) -> NodeFormat {
    if opts.node_format_explicit {
        opts.node_format
    } else if html {
        NodeFormat::Html
    } else {
        NodeFormat::Xml
    }
}

fn convert_item_nodes(item: &Item, fmt: NodeFormat) -> Item {
    match item {
        Item::Node(n) => Item::String(render_node_value(n, fmt)),
        Item::Object(props) => Item::Object(
            props
                .iter()
                .map(|(k, v)| (k.clone(), convert_seq_nodes(v, fmt)))
                .collect(),
        ),
        Item::Array(members) => Item::Array(
            members
                .iter()
                .map(|m| convert_seq_nodes(m, fmt))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn convert_seq_nodes(seq: &Sequence, fmt: NodeFormat) -> Sequence {
    seq.iter().map(|i| convert_item_nodes(i, fmt)).collect()
}

fn json_compact_spaced(v: &Json) -> String {
    match v {
        Json::Null => "null".into(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => n.to_string(),
        Json::String(s) => serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into()),
        Json::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(json_compact_spaced).collect();
            format!("[{}]", parts.join(", "))
        }
        Json::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, val)| {
                    format!(
                        "{}: {}",
                        serde_json::to_string(k).unwrap_or_else(|_| "\"\"".into()),
                        json_compact_spaced(val)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn json_is_scalar(v: &Json) -> bool {
    !matches!(v, Json::Array(_) | Json::Object(_))
}

fn json_pretty_xidel(v: &Json, indent: usize) -> String {
    let pad = "  ".repeat(indent);
    match v {
        Json::Array(arr) => {
            if arr.is_empty() {
                return "[]".into();
            }
            if arr.iter().all(json_is_scalar) {
                let parts: Vec<String> = arr.iter().map(json_compact_spaced).collect();
                return format!("[{}]", parts.join(", "));
            }
            let mut out = String::from("[\n");
            for (i, val) in arr.iter().enumerate() {
                out.push_str(&"  ".repeat(indent + 1));
                out.push_str(&json_pretty_xidel(val, indent + 1));
                if i + 1 < arr.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&pad);
            out.push(']');
            out
        }
        Json::Object(map) => {
            if map.is_empty() {
                return "{}".into();
            }
            let mut out = String::from("{\n");
            let len = map.len();
            for (i, (k, val)) in map.iter().enumerate() {
                out.push_str(&"  ".repeat(indent + 1));
                out.push_str(&serde_json::to_string(k).unwrap_or_else(|_| "\"\"".into()));
                out.push_str(": ");
                out.push_str(&json_pretty_xidel(val, indent + 1));
                if i + 1 < len {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&pad);
            out.push('}');
            out
        }
        other => json_compact_spaced(other),
    }
}

fn json_pretty_item(item: &Item) -> String {
    json_pretty_xidel(&item_to_json(item), 0)
}

fn json_compact_spaced_item(item: &Item) -> String {
    json_compact_spaced(&item_to_json(item))
}

pub fn render_item_adhoc(item: &Item, opts: &OutputOptions) -> String {
    match item {
        Item::Typed(inner, annotation) if annotation == "xs:dayTimeDuration" => {
            format_day_time_duration(inner.to_number().unwrap_or(0.0))
        }
        Item::Typed(inner, annotation) if annotation == "xs:decimal-literal" => {
            inner.string_value()
        }
        Item::Typed(inner, annotation) if matches!(annotation.as_str(), "xs:float" | "xs:double") => {
            inner.to_number().map(format_xpath_float).unwrap_or_default()
        }
        Item::Typed(inner, _) => render_item_adhoc(inner, opts),
        Item::String(s) => {
            if opts.print_type_annotations {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s.clone()
            }
        }
        Item::Bool(b) => b.to_string(),
        Item::Int(i) => i.to_string(),
        Item::Float(f) => format_double(*f),
        Item::Null => "null".into(),
        Item::Node(n) => render_node_adhoc(n, opts),
        Item::Object(_) | Item::Array(_) => {
            if opts.json_compact {
                json_compact_spaced_item(item)
            } else {
                json_pretty_item(item)
            }
        }
        Item::Function(_) => String::new(),
    }
}

fn render_item_adhoc_compact(item: &Item, opts: &OutputOptions) -> String {
    match item {
        Item::Object(_) | Item::Array(_) => json_compact_spaced_item(item),
        Item::Node(n) => render_node_adhoc(n, opts),
        other => render_item_adhoc(other, opts),
    }
}

fn assign_parts(seq: &Sequence) -> (Option<&Item>, &[Item]) {
    match seq.split_first() {
        Some((first, rest)) => (Some(first), rest),
        None => (None, &[]),
    }
}

fn render_adhoc(records: &[Record], opts: &OutputOptions) -> String {
    // Each entry is (rendered text, whether it came from a node value).
    // Upstream's final line break suppresses only when the last non-empty
    // item was a node whose text already ended in a line break; string
    // results keep the regular final line break.
    let mut lines: Vec<(String, bool)> = Vec::new();
    for record in records {
        if opts.print_type_annotations && !record.is_pattern {
            let mut values: Sequence = Vec::new();
            for ev in &record.events {
                match ev {
                    PatEvent::Value(item) => values.push(item.clone()),
                    PatEvent::Assign(name, seq) => {
                        if opts.hide_variable_names {
                            for item in seq {
                                lines.push((
                                    render_item_adhoc(item, opts),
                                    matches!(item, Item::Node(_)),
                                ));
                            }
                            continue;
                        }
                        let (first, rest) = assign_parts(seq);
                        match first {
                            Some(item) => {
                                lines.push((
                                    format!("{} := {}", name, render_item_typed(item, opts)),
                                    matches!(item, Item::Node(_)),
                                ));
                                for item in rest {
                                    lines.push((
                                        render_item_typed(item, opts),
                                        matches!(item, Item::Node(_)),
                                    ));
                                }
                            }
                            None => lines.push((format!("{} := ", name), false)),
                        }
                    }
                }
            }
            if values.is_empty() && record.events.is_empty() {
                lines.push(("()".into(), false));
            } else if !values.is_empty() {
                lines.push((render_typed_sequence(&values, opts), false));
            }
            continue;
        }
        // In a template with named variables, unnamed markers are printed as
        // assignments to the default variable name.  A template with only
        // unnamed markers prints plain values.
        let label_unnamed = record.is_pattern
            && !opts.hide_variable_names
            && record
                .events
                .iter()
                .any(|ev| matches!(ev, PatEvent::Assign(_, _)));
        for ev in &record.events {
            match ev {
                PatEvent::Value(item) => {
                    let rendered = if opts.print_type_annotations {
                        render_item_typed(item, opts)
                    } else {
                        render_item_adhoc(item, opts)
                    };
                    let is_node = matches!(item, Item::Node(_));
                    if label_unnamed {
                        lines.push((
                            format!("{} := {}", opts.default_variable_name, rendered),
                            is_node,
                        ));
                    } else {
                        lines.push((rendered, is_node));
                    }
                }
                PatEvent::Assign(name, seq) => {
                    if opts.hide_variable_names {
                        for item in seq {
                            lines.push((
                                render_item_adhoc(item, opts),
                                matches!(item, Item::Node(_)),
                            ));
                        }
                        continue;
                    }
                    let (first, rest) = assign_parts(seq);
                    match first {
                        Some(item) => {
                            let val = if opts.print_type_annotations {
                                render_item_typed(item, opts)
                            } else {
                                render_item_adhoc_compact(item, opts)
                            };
                            lines.push((format!("{} := {}", name, val), matches!(item, Item::Node(_))));
                            for item in rest {
                                lines.push((
                                    render_item_adhoc_compact(item, opts),
                                    matches!(item, Item::Node(_)),
                                ));
                            }
                        }
                        None => lines.push((format!("{} := ", name), false)),
                    }
                }
            }
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines
        .iter()
        .map(|(line, _)| line.as_str())
        .collect::<Vec<_>>()
        .join(&opts.separator);
    let last_nonempty = lines.iter().rev().find(|(line, _)| !line.is_empty());
    let suppress_final_break = last_nonempty
        .map(|(line, is_node)| {
            *is_node && (line.ends_with('\n') || line.ends_with('\r'))
        })
        .unwrap_or(false);
    if !suppress_final_break {
        out.push('\n');
    }
    out
}

fn render_item_typed(item: &Item, _opts: &OutputOptions) -> String {
    match item {
        Item::Typed(inner, annotation) if annotation == "xs:decimal-literal" => {
            inner.string_value()
        }
        Item::Typed(inner, annotation) => format!(
            "{}(\"{}\")",
            annotation,
            inner.string_value().replace('"', "\"\"")
        ),
        Item::String(s) => format!("\"{}\"", s.replace('"', "\"\"")),
        Item::Int(i) => i.to_string(),
        Item::Float(f) => format_double(*f),
        Item::Bool(b) => b.to_string(),
        Item::Null => "null".into(),
        Item::Node(n) => format!("\"{}\"", n.string_value().replace('"', "\"\"")),
        Item::Object(_) | Item::Array(_) => json_pretty_item(item),
        Item::Function(_) => String::new(),
    }
}

fn render_typed_sequence(seq: &Sequence, opts: &OutputOptions) -> String {
    match seq.len() {
        0 => "()".into(),
        1 => render_item_typed(&seq[0], opts),
        _ => {
            let parts: Vec<String> = seq.iter().map(|i| render_item_typed(i, opts)).collect();
            format!("({})", parts.join(&format!(", {}", opts.separator)))
        }
    }
}

/// Typed-sequence rendering for raw XML output.  Nodes remain actual XML
/// elements while all atomic/structured values are escaped as text.
fn render_typed_sequence_raw(seq: &Sequence, fmt: NodeFormat, html: bool, opts: &OutputOptions) -> String {
    let one = |item: &Item| -> String {
        if matches!(item.untyped(), Item::Node(_)) {
            raw_xml_item(item, fmt, html, opts)
        } else {
            escape_text_quotes(&render_item_typed(item, opts))
        }
    };
    match seq.len() {
        0 => "()".into(),
        1 => one(&seq[0]),
        _ => {
            let parts: Vec<String> = seq.iter().map(one).collect();
            format!("({})", parts.join(&format!(", {}", opts.separator)))
        }
    }
}

// ---------------------------------------------------------------------------
// JSON-wrapped
// ---------------------------------------------------------------------------

pub fn record_to_json(record: &Record, opts: &OutputOptions) -> Json {
    let default_name = opts.default_variable_name.as_str();
    let fmt = node_format_for_values(opts);
    if record.is_pattern {
        let mut props: Vec<(String, Sequence)> = Vec::new();
        for ev in &record.events {
            match ev {
                PatEvent::Assign(name, seq) => {
                    let seq = convert_seq_nodes(seq, fmt);
                    if let Some((_, existing)) = props.iter_mut().find(|(n, _)| n == name) {
                        existing.extend(seq);
                    } else {
                        props.push((name.clone(), seq));
                    }
                }
                PatEvent::Value(item) => {
                    let item = convert_item_nodes(item, fmt);
                    if let Some((_, existing)) = props.iter_mut().find(|(n, _)| n == default_name) {
                        existing.push(item);
                    } else {
                        props.push((default_name.to_string(), vec![item]));
                    }
                }
            }
        }
        return item_to_json(&Item::Object(props));
    }
    let mut values: Sequence = Vec::new();
    let mut vars: Vec<(String, Sequence)> = Vec::new();
    for ev in &record.events {
        match ev {
            PatEvent::Value(item) => values.push(convert_item_nodes(item, fmt)),
            PatEvent::Assign(name, seq) => {
                let seq = convert_seq_nodes(seq, fmt);
                if let Some((_, existing)) = vars.iter_mut().find(|(n, _)| n == name) {
                    existing.extend(seq);
                } else {
                    vars.push((name.clone(), seq));
                }
            }
        }
    }
    if !vars.is_empty() {
        let mut props = vars;
        if !values.is_empty() {
            if let Some((_, existing)) = props.iter_mut().find(|(n, _)| n == default_name) {
                existing.extend(values);
            } else {
                props.push((default_name.to_string(), values));
            }
        }
        return item_to_json(&Item::Object(props));
    }
    sequence_to_json(&values)
}

/// Compact JSON with Xidel's spaces after commas and colons.
fn json_wrapped_compact(v: &Json) -> String {
    match v {
        Json::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(json_wrapped_compact).collect();
            format!("[{}]", parts.join(", "))
        }
        Json::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, val)| {
                    format!(
                        "{}: {}",
                        serde_json::to_string(k).unwrap_or_else(|_| "\"\"".into()),
                        json_wrapped_compact(val)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        other => json_compact_spaced(other),
    }
}

/// Xidel's json-wrapped pretty style: one property per line, no indentation,
/// scalar arrays inline and a trailing space after list commas.
fn json_wrapped_pretty(v: &Json) -> String {
    match v {
        Json::Array(arr) => {
            if arr.is_empty() {
                return "[]".into();
            }
            if arr.iter().all(json_is_scalar) {
                let parts: Vec<String> = arr.iter().map(json_wrapped_compact).collect();
                return format!("[{}]", parts.join(", "));
            }
            let parts: Vec<String> = arr.iter().map(json_wrapped_pretty).collect();
            format!("[\n{}\n]", parts.join(", \n"))
        }
        Json::Object(map) => {
            if map.is_empty() {
                return "{}".into();
            }
            let parts: Vec<String> = map
                .iter()
                .map(|(k, val)| {
                    format!(
                        "{}: {}",
                        serde_json::to_string(k).unwrap_or_else(|_| "\"\"".into()),
                        json_wrapped_pretty(val)
                    )
                })
                .collect();
            format!("{{\n{}\n}}", parts.join(", \n"))
        }
        other => json_compact_spaced(other),
    }
}

fn render_json_wrapped(records: &[Record], opts: &OutputOptions) -> String {
    if records.is_empty() {
        return "[]\n".into();
    }
    let mut out = String::from("[\n");
    let len = records.len();
    for (i, record) in records.iter().enumerate() {
        let value = record_to_json(record, opts);
        let is_wrapper = record.is_pattern
            || record
                .events
                .iter()
                .any(|ev| matches!(ev, PatEvent::Assign(_, _)));
        if is_wrapper {
            out.push_str(&json_wrapped_pretty(&value));
        } else {
            out.push_str(&json_wrapped_compact(&value));
        }
        if i + 1 < len {
            out.push_str(", \n");
        } else {
            out.push('\n');
        }
    }
    out.push_str("]\n");
    out
}

// ---------------------------------------------------------------------------
// XML-wrapped
// ---------------------------------------------------------------------------

fn xml_escape_text(s: &str) -> String {
    escape_text(s)
}

fn xml_name(name: &str) -> String {
    let mut out = String::new();
    for (i, ch) in name.chars().enumerate() {
        if i == 0 {
            if ch == '_' || ch.is_alphabetic() {
                out.push(ch);
            } else {
                out.push('_');
            }
        } else if ch == '_' || ch == '-' || ch == '.' || ch.is_alphanumeric() {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "_".into()
    } else {
        out
    }
}

fn value_text(item: &Item, opts: &OutputOptions) -> String {
    match item {
        Item::Node(n) => render_node_value(n, node_format_for_values(opts)),
        _ => item.string_value(),
    }
}

fn is_valid_xml_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first == '_' || first.is_alphabetic()) {
        return false;
    }
    if !chars.all(|c| c == '_' || c == '-' || c == '.' || c.is_alphanumeric()) {
        return false;
    }
    !matches!(name.to_ascii_lowercase().as_str(), "xml" | "xmlns")
}

fn xml_from_json(v: &Json) -> String {
    match v {
        Json::Object(map) => {
            let mut out = String::from("<object>");
            for (k, val) in map {
                if is_valid_xml_name(k) {
                    out.push('<');
                    out.push_str(k);
                    out.push('>');
                    out.push_str(&xml_from_json(val));
                    out.push_str("</");
                    out.push_str(k);
                    out.push('>');
                } else {
                    out.push_str("<_ key=\"");
                    out.push_str(&crate::dom::escape_attr(k));
                    out.push_str("\">");
                    out.push_str(&xml_from_json(val));
                    out.push_str("</_>");
                }
            }
            out.push_str("</object>");
            out
        }
        Json::Array(arr) => {
            let mut out = String::from("<seq>");
            for v in arr {
                out.push_str("<e>");
                out.push_str(&xml_from_json(v));
                out.push_str("</e>");
            }
            out.push_str("</seq>");
            out
        }
        Json::String(s) => xml_escape_text(s),
        Json::Number(n) => n.to_string(),
        Json::Bool(b) => b.to_string(),
        Json::Null => "null".into(),
    }
}

fn xml_wrapped_record(record: &Record, opts: &OutputOptions) -> String {
    let default_name = opts.default_variable_name.as_str();
    if record.is_pattern {
        let mut props: Vec<(String, Sequence)> = Vec::new();
        for ev in &record.events {
            match ev {
                PatEvent::Assign(name, seq) => {
                    if let Some((_, existing)) = props.iter_mut().find(|(n, _)| n == name) {
                        existing.extend(seq.clone());
                    } else {
                        props.push((name.clone(), seq.clone()));
                    }
                }
                PatEvent::Value(item) => {
                    if let Some((_, existing)) = props.iter_mut().find(|(n, _)| n == default_name) {
                        existing.push(item.clone());
                    } else {
                        props.push((default_name.to_string(), vec![item.clone()]));
                    }
                }
            }
        }
        if props.is_empty() {
            return "<e></e>".into();
        }
        let mut out = String::from("<e>\n<object>\n");
        for (name, seq) in &props {
            let tag = xml_name(name);
            for it in seq {
                out.push('<');
                out.push_str(&tag);
                out.push('>');
                out.push_str(&xml_escape_text(&value_text(it, opts)));
                out.push_str("</");
                out.push_str(&tag);
                out.push_str(">\n");
            }
        }
        out.push_str("</object>\n</e>");
        return out;
    }
    // Non-pattern expression.
    let mut values: Sequence = Vec::new();
    let mut vars: Vec<(String, Sequence)> = Vec::new();
    for ev in &record.events {
        match ev {
            PatEvent::Value(item) => values.push(item.clone()),
            PatEvent::Assign(name, seq) => {
                if let Some((_, existing)) = vars.iter_mut().find(|(n, _)| n == name) {
                    existing.extend(seq.clone());
                } else {
                    vars.push((name.clone(), seq.clone()));
                }
            }
        }
    }
    if !vars.is_empty() {
        if !values.is_empty() {
            if let Some((_, existing)) = vars.iter_mut().find(|(n, _)| n == default_name) {
                existing.extend(values);
            } else {
                vars.push((default_name.to_string(), values));
            }
        }
        let mut out = String::from("<e>\n<object>\n");
        for (name, seq) in &vars {
            let tag = xml_name(name);
            for it in seq {
                out.push('<');
                out.push_str(&tag);
                out.push('>');
                out.push_str(&xml_escape_text(&value_text(it, opts)));
                out.push_str("</");
                out.push_str(&tag);
                out.push_str(">\n");
            }
        }
        out.push_str("</object>\n</e>");
        return out;
    }
    match values.len() {
        0 => "<e><seq/></e>".into(),
        1 => {
            let it = &values[0];
            match it {
                Item::Object(_) | Item::Array(_) => {
                    let json = item_to_json(it);
                    format!("<e>{}</e>", xml_from_json(&json))
                }
                _ => format!("<e>{}</e>", xml_escape_text(&value_text(it, opts))),
            }
        }
        _ => {
            let mut out = String::from("<e><seq>");
            for it in values {
                out.push_str("<e>");
                out.push_str(&xml_escape_text(&value_text(&it, opts)));
                out.push_str("</e>");
            }
            out.push_str("</seq></e>");
            out
        }
    }
}

fn render_xml_wrapped(records: &[Record], opts: &OutputOptions) -> String {
    let mut out = String::new();
    let decl = declaration(opts, false);
    if !decl.is_empty() {
        out.push_str(&decl);
        out.push('\n');
    }
    out.push_str("<seq>\n");
    for record in records {
        out.push_str(&xml_wrapped_record(record, opts));
        out.push('\n');
    }
    out.push_str("</seq>\n");
    out
}

// ---------------------------------------------------------------------------
// Raw XML / HTML
// ---------------------------------------------------------------------------

fn escape_text_quotes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn raw_xml_item(item: &Item, fmt: NodeFormat, html_container: bool, opts: &OutputOptions) -> String {
    match item {
        Item::Typed(inner, _) => raw_xml_item(inner, fmt, html_container, opts),
        Item::Node(n) => {
            if fmt == NodeFormat::Text {
                escape_text(&n.string_value())
            } else {
                render_node_with_format(n, fmt, opts)
            }
        }
        Item::String(s) => escape_text(s),
        Item::Bool(b) => b.to_string(),
        Item::Int(i) => i.to_string(),
        Item::Float(f) => format_double(*f),
        Item::Null => "null".into(),
        Item::Object(_) | Item::Array(_) => {
            if html_container {
                escape_text(&json_pretty_item(item))
            } else {
                escape_text_quotes(&json_pretty_item(item))
            }
        }
        Item::Function(_) => String::new(),
    }
}

fn raw_assign_var(name: &str, seq: &Sequence, html: bool, fmt: NodeFormat, opts: &OutputOptions) -> String {
    if html {
        let mut content = String::new();
        for (i, it) in seq.iter().enumerate() {
            if i > 0 {
                content.push('\n');
            }
            content.push_str(&raw_xml_item(it, fmt, true, opts));
        }
        format!("<span class=\"{}\">{}</span>", crate::dom::escape_attr(name), content)
    } else {
        let tag = xml_name(name);
        let mut content = String::new();
        for (i, it) in seq.iter().enumerate() {
            if i > 0 {
                content.push('\n');
            }
            content.push_str(&raw_xml_item(it, fmt, false, opts));
        }
        format!("<{tag}>{content}</{tag}>", tag = tag)
    }
}

fn render_raw_xml(records: &[Record], opts: &OutputOptions, html: bool) -> String {
    let fmt = node_format_for_raw(opts, html);
    let default_name = opts.default_variable_name.clone();
    let sep = opts.separator.clone();
    // A sequence of bare variable assignments is treated as a sequence of
    // root elements.  A single assignment per extract is emitted directly; a
    // single extract producing multiple elements gets one wrapper.
    let all_pure_assignments = !records.is_empty()
        && records.iter().all(|r| {
            !r.events.is_empty()
                && r.events
                    .iter()
                    .all(|ev| matches!(ev, PatEvent::Assign(_, _)))
        })
        && !opts.print_type_annotations
        && opts.header.is_none()
        && opts.footer.is_none();
    if all_pure_assignments {
        let mut record_parts: Vec<String> = Vec::new();
        for record in records {
            let mut parts: Vec<String> = Vec::new();
            for ev in &record.events {
                if let PatEvent::Assign(name, seq) = ev {
                    parts.push(raw_assign_var(name, seq, html, fmt, opts));
                }
            }
            if parts.len() > 1 {
                let (open, close) = if html {
                    ("<html><body>", "</body></html>")
                } else {
                    ("<xml>", "</xml>")
                };
                let body = parts.join(&sep);
                let wrapped = if sep == "\n" {
                    format!("{}\n{}\n{}", open, body, close)
                } else {
                    format!("{}{}{}", open, body, close)
                };
                record_parts.push(wrapped);
            } else if let Some(p) = parts.into_iter().next() {
                record_parts.push(p);
            }
        }
        let mut out = String::new();
        let decl = declaration(opts, html);
        if !decl.is_empty() {
            out.push_str(&decl);
            out.push('\n');
        }
        out.push_str(&record_parts.join(&sep));
        if !record_parts.is_empty() {
            out.push('\n');
        }
        return out;
    }
    // (rendered, is_plain_value, single_node)
    let mut parts: Vec<(String, bool, bool)> = Vec::new();
    let mut wrapped_assignments = false;
    let mut has_plain_values = false;
    for record in records {
        if opts.print_type_annotations && !record.is_pattern {
            let mut values: Sequence = Vec::new();
            for ev in &record.events {
                match ev {
                    PatEvent::Value(item) => values.push(item.clone()),
                    PatEvent::Assign(name, seq) => {
                        parts.push((raw_assign_var(name, seq, html, fmt, opts), false, false));
                    }
                }
            }
            if values.is_empty() && record.events.is_empty() {
                has_plain_values = true;
                parts.push(("()".to_string(), true, false));
            } else if !values.is_empty() {
                has_plain_values = true;
                let text = if values
                    .iter()
                    .any(|item| matches!(item.untyped(), Item::Node(_)))
                {
                    render_typed_sequence_raw(&values, fmt, html, opts)
                } else {
                    escape_text_quotes(&render_typed_sequence(&values, opts))
                };
                parts.push((text, true, false));
            }
            continue;
        }
        let label_unnamed = record.is_pattern
            && record
                .events
                .iter()
                .any(|ev| matches!(ev, PatEvent::Assign(_, _)));
        for ev in &record.events {
            match ev {
                PatEvent::Value(item) => {
                    if label_unnamed {
                        wrapped_assignments = true;
                        has_plain_values = true;
                        parts.push((
                            raw_assign_var(&default_name, &vec![item.clone()], html, fmt, opts),
                            false,
                            false,
                        ));
                    } else {
                        has_plain_values = true;
                        let single_node = matches!(item, Item::Node(n) if n.is_element() || n.is_document());
                        parts.push((raw_xml_item(item, fmt, html, opts), true, single_node));
                    }
                }
                PatEvent::Assign(name, seq) => {
                    wrapped_assignments = true;
                    parts.push((raw_assign_var(name, seq, html, fmt, opts), false, false));
                }
            }
        }
    }
    let decl = declaration(opts, html);
    let sep = opts.separator.clone();
    let custom_header = opts.header.clone();
    let custom_footer = opts.footer.clone();
    // A single element/document value (without assignments) can be emitted as
    // the document itself when nodes are rendered natively for this format.
    let direct_single = parts.len() == 1
        && parts[0].1
        && parts[0].2
        && fmt != NodeFormat::Text
        && !wrapped_assignments;
    let mut out = String::new();
    if !decl.is_empty() {
        out.push_str(&decl);
        out.push('\n');
    }
    if custom_header.is_some() || custom_footer.is_some() {
        let header = custom_header.unwrap_or_else(|| if html { "<html><body>".into() } else { "<xml>".into() });
        let footer = custom_footer.unwrap_or_else(|| if html { "</body></html>".into() } else { "</xml>".into() });
        out.push_str(&header);
        let body = parts
            .iter()
            .map(|(s, _, _)| s.clone())
            .collect::<Vec<_>>()
            .join(&sep);
        out.push_str(&body);
        out.push_str(&footer);
        return out;
    }
    if direct_single {
        out.push_str(&parts[0].0);
        out.push('\n');
        return out;
    }
    // When the output consists solely of variable assignments (pure named
    // elements/spans), those assignments are already complete XML/HTML
    // fragments and Xidel does not add a synthetic wrapper.
    if !has_plain_values && !parts.is_empty() {
        let body = parts
            .iter()
            .map(|(s, _, _)| s.clone())
            .collect::<Vec<_>>()
            .join(&sep);
        out.push_str(&body);
        out.push('\n');
        return out;
    }
    let body = parts
        .iter()
        .map(|(s, _, _)| s.clone())
        .collect::<Vec<_>>()
        .join(&sep);
    if sep != "\n" {
        if html {
            out.push_str("<html><body>");
            out.push_str(&body);
            out.push_str("</body></html>\n");
        } else {
            out.push_str("<xml>");
            out.push_str(&body);
            out.push_str("</xml>\n");
        }
        return out;
    }
    if html {
        out.push_str("<html><body>");
        out.push('\n');
        out.push_str(&body);
        if !body.is_empty() {
            out.push('\n');
        }
        out.push_str("</body></html>\n");
    } else {
        out.push_str("<xml>");
        out.push('\n');
        out.push_str(&body);
        if !body.is_empty() {
            out.push('\n');
        }
        out.push_str("</xml>\n");
    }
    out
}

// ---------------------------------------------------------------------------
// bash / cmd
// ---------------------------------------------------------------------------

enum VarOp {
    Value(String, Option<String>),
    Empty(String),
}

fn collect_var_ops(records: &[Record], default_name: &str, annotated: bool) -> Vec<VarOp> {
    let mut ops: Vec<VarOp> = Vec::new();
    for record in records {
        if record.events.is_empty() {
            // An extract expression that returned the empty sequence still
            // occupies a slot in bash/cmd arrays.  With type annotations it
            // is represented as "()".
            ops.push(VarOp::Value(
                default_name.to_string(),
                if annotated { Some("()".to_string()) } else { None },
            ));
            continue;
        }
        for ev in &record.events {
            match ev {
                PatEvent::Value(item) => {
                    ops.push(VarOp::Value(
                        default_name.to_string(),
                        Some(render_item_string(item, annotated)),
                    ));
                }
                PatEvent::Assign(name, seq) => {
                    if seq.is_empty() {
                        ops.push(VarOp::Empty(name.clone()));
                    } else {
                        for it in seq {
                            ops.push(VarOp::Value(name.clone(), Some(render_item_string(it, annotated))));
                        }
                    }
                }
            }
        }
    }
    ops
}

fn render_item_string(item: &Item, annotated: bool) -> String {
    match item {
        Item::Typed(inner, annotation) => {
            if annotated {
                format!(
                    "{}(\"{}\")",
                    annotation,
                    inner.string_value().replace('"', "\"\"")
                )
            } else {
                render_item_string(inner, annotated)
            }
        }
        Item::String(s) => {
            if annotated {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s.clone()
            }
        }
        Item::Bool(b) => b.to_string(),
        Item::Int(i) => i.to_string(),
        Item::Float(f) => format_double(*f),
        Item::Node(n) => n.string_value(),
        Item::Null => "null".into(),
        Item::Object(_) | Item::Array(_) => serialize_json_item(item, true),
        Item::Function(_) => String::new(),
    }
}

fn bash_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars().any(|c| c == '\n' || c == '\r' || c == '\t') {
        let mut out = String::from("$'");
        for c in s.chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\\' => out.push_str("\\\\"),
                '\'' => out.push_str("\\'"),
                other => out.push(other),
            }
        }
        out.push('\'');
        out
    } else {
        // Plain single-quoted shell string; embedded single quotes are
        // represented by closing, double-quoting the quote, and reopening.
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

fn render_bash(records: &[Record], opts: &OutputOptions) -> String {
    let ops = collect_var_ops(records, &opts.default_variable_name, opts.print_type_annotations);
    let mut out = String::new();
    // number of values seen per variable
    let mut counts: Vec<(String, usize)> = Vec::new();
    for op in ops {
        match op {
            VarOp::Value(name, val) => {
                let count = counts
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, c)| *c)
                    .unwrap_or(0);
                if count == 0 {
                    match val {
                        Some(v) => out.push_str(&format!("{}={}\n", name, bash_quote(&v))),
                        None => out.push_str(&format!("{}=\n", name)),
                    }
                } else {
                    if count == 1 {
                        out.push_str(&format!("{}[0]=\"${}\"\n", name, name));
                    }
                    match val {
                        Some(v) => out.push_str(&format!("{}[{}]={}\n", name, count, bash_quote(&v))),
                        None => out.push_str(&format!("{}[{}]=\n", name, count)),
                    }
                }
                if let Some((_, c)) = counts.iter_mut().find(|(n, _)| *n == name) {
                    *c += 1;
                } else {
                    counts.push((name, 1));
                }
            }
            VarOp::Empty(name) => {
                let count = counts
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, c)| *c)
                    .unwrap_or(0);
                if count == 0 {
                    out.push_str(&format!("{}=\n", name));
                    counts.push((name, 0));
                } else {
                    out.push_str(&format!("{}[{}]=\n", name, count));
                    if let Some((_, c)) = counts.iter_mut().find(|(n, _)| *n == name) {
                        *c += 1;
                    }
                }
            }
        }
    }
    out
}

fn cmd_escape(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            '^' => out.push_str("^^"),
            '&' => out.push_str("^&"),
            '|' => out.push_str("^|"),
            '<' => out.push_str("^<"),
            '>' => out.push_str("^>"),
            ';' => out.push_str("^;"),
            _ => out.push(ch),
        }
    }
    out
}

struct CmdState {
    name: String,
    values: Vec<Option<String>>,
    empty_seen: bool,
}

fn render_cmd(records: &[Record], opts: &OutputOptions) -> String {
    let ops = collect_var_ops(records, &opts.default_variable_name, opts.print_type_annotations);
    let mut out = String::new();
    let mut vars: Vec<CmdState> = Vec::new();
    for op in ops {
        match op {
            VarOp::Value(name, val) => {
                if !vars.iter().any(|v| v.name == name) {
                    vars.push(CmdState {
                        name: name.clone(),
                        values: Vec::new(),
                        empty_seen: false,
                    });
                }
                let state = vars.iter_mut().find(|v| v.name == name).unwrap();
                let text = val.unwrap_or_default();
                let escaped = cmd_escape(&text);
                match state.values.len() {
                    0 => {
                        out.push_str(&format!("SET {}={}\n", name, escaped));
                        state.values.push(Some(text));
                    }
                    1 => {
                        let first = state.values[0].clone().unwrap_or_default();
                        out.push_str(&format!("SET {}[0]={}\n", name, cmd_escape(&first)));
                        out.push_str(&format!("SET {}[1]={}\n", name, escaped));
                        state.values.push(Some(text));
                    }
                    n => {
                        out.push_str(&format!("SET {}[{}]={}\n", name, n, escaped));
                        state.values.push(Some(text));
                    }
                }
            }
            VarOp::Empty(name) => {
                if !vars.iter().any(|v| v.name == name) {
                    vars.push(CmdState {
                        name: name.clone(),
                        values: Vec::new(),
                        empty_seen: true,
                    });
                    out.push_str(&format!("SET {}=\n", name));
                } else {
                    let state = vars.iter_mut().find(|v| v.name == name).unwrap();
                    state.empty_seen = true;
                    if state.values.is_empty() {
                        out.push_str(&format!("SET {}=\n", name));
                    } else {
                        let idx = state.values.len();
                        out.push_str(&format!("SET {}[{}]=\n", name, idx));
                        state.values.push(Some(String::new()));
                    }
                }
            }
        }
    }
    for state in &vars {
        if state.values.len() > 1 {
            out.push_str(&format!("SET #{}={}\n", state.name, state.values.len()));
        }
    }
    out
}
