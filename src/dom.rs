//! A small arena based DOM used for HTML/XML parsing, XPath, patterns and
//! output serialization.
//!
//! Documents are immutable after parsing and shared through `Arc`, so node
//! references can be cloned cheaply and compared by identity.  Construction of
//! new nodes happens in an owned `Document` which is frozen into an `Arc` at
//! the end.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use html5ever::tendril::TendrilSink;
use html5ever::{parse_document, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use quick_xml::events::Event;
use quick_xml::Reader;

static NEXT_DOC_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn next_doc_seq() -> u64 {
    NEXT_DOC_SEQ.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputFormat {
    Auto,
    Html,
    Xml,
    XmlStrict,
    Json,
    JsonStrict,
    Text,
}

impl InputFormat {
    pub fn parse(s: &str) -> Option<InputFormat> {
        Some(match s.to_ascii_lowercase().as_str() {
            "auto" => InputFormat::Auto,
            "html" => InputFormat::Html,
            "xml" => InputFormat::Xml,
            "xml-strict" => InputFormat::XmlStrict,
            "json" => InputFormat::Json,
            "json-strict" => InputFormat::JsonStrict,
            "text" => InputFormat::Text,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKindTag {
    Document,
    Element,
    Text,
    Comment,
    ProcessingInstruction,
    Doctype,
}

#[derive(Clone, Debug)]
pub struct Attribute {
    pub name: String,
    pub value: String,
    pub prefix: Option<String>,
    pub namespace: Option<String>,
    pub owner: NodeId,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: NodeKindTag,
    pub name: String,
    pub value: String,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub attrs: Vec<usize>,
    pub order: u64,
    pub prefix: Option<String>,
    pub namespace: Option<String>,
    pub public_id: Option<String>,
    pub system_id: Option<String>,
}

pub type NodeId = usize;

#[derive(Debug)]
pub struct Document {
    pub seq: u64,
    pub nodes: Vec<Node>,
    pub attrs: Vec<Attribute>,
    pub root: NodeId,
    pub url: Option<String>,
    pub format: InputFormat,
    pub raw: String,
    pub content_type: Option<String>,
    /// True for documents synthesized by element constructors; the top-level
    /// element acts as the root of constructed nodes (Xidel's fn:root).
    pub synthetic: bool,
}

impl Document {
    pub fn new(format: InputFormat, raw: &str, url: Option<String>) -> Document {
        let seq = next_doc_seq();
        let root = Node {
            kind: NodeKindTag::Document,
            name: "#document".into(),
            value: String::new(),
            parent: None,
            children: Vec::new(),
            attrs: Vec::new(),
            order: 0,
            prefix: None,
            namespace: None,
            public_id: None,
            system_id: None,
        };
        Document {
            seq,
            nodes: vec![root],
            attrs: Vec::new(),
            root: 0,
            url,
            format,
            raw: raw.to_string(),
            content_type: None,
            synthetic: false,
        }
    }

    pub fn push_node(&mut self, kind: NodeKindTag, name: &str, value: &str) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind,
            name: name.to_string(),
            value: value.to_string(),
            parent: None,
            children: Vec::new(),
            attrs: Vec::new(),
            order: 0,
            prefix: None,
            namespace: None,
            public_id: None,
            system_id: None,
        });
        id
    }

    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        if let Some(old) = self.nodes[child].parent {
            if old != parent {
                self.nodes[old].children.retain(|c| *c != child);
            }
        }
        self.nodes[child].parent = Some(parent);
        if !self.nodes[parent].children.contains(&child) {
            self.nodes[parent].children.push(child);
        }
    }

    pub fn add_attribute(&mut self, owner: NodeId, name: &str, value: &str) -> usize {
        let (prefix, _local) = split_qname(name);
        let idx = self.attrs.len();
        self.attrs.push(Attribute {
            name: name.to_string(),
            value: value.to_string(),
            prefix,
            namespace: None,
            owner,
        });
        self.nodes[owner].attrs.push(idx);
        idx
    }

    pub fn append_text(&mut self, parent: NodeId, text: &str) -> NodeId {
        if text.is_empty() {
            return parent;
        }
        if let Some(&last) = self.nodes[parent].children.last() {
            if self.nodes[last].kind == NodeKindTag::Text {
                self.nodes[last].value.push_str(text);
                return last;
            }
        }
        let id = self.push_node(NodeKindTag::Text, "#text", text);
        self.append_child(parent, id);
        id
    }

    /// Compute preorder numbers used for document order comparisons.
    pub fn finalize_order(&mut self) {
        let mut counter = 0u64;
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            self.nodes[id].order = counter;
            counter += 1;
            let children = self.nodes[id].children.clone();
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
    }

    pub fn freeze(self) -> Arc<Document> {
        Arc::new(self)
    }
}

#[derive(Clone)]
pub struct NodeRef {
    pub doc: Arc<Document>,
    pub id: NodeId,
    /// `Some(index into doc.attrs)` when this reference denotes an attribute.
    pub attr: Option<usize>,
}

impl std::fmt::Debug for NodeRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "NodeRef({}, {}{})",
            self.doc.seq,
            self.id,
            self.attr.map(|i| format!("#attr{i}")).unwrap_or_default()
        )
    }
}

impl PartialEq for NodeRef {
    fn eq(&self, other: &Self) -> bool {
        self.doc.seq == other.doc.seq && self.id == other.id && self.attr == other.attr
    }
}

impl Eq for NodeRef {}

impl std::hash::Hash for NodeRef {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.doc.seq.hash(state);
        self.id.hash(state);
        self.attr.hash(state);
    }
}

impl NodeRef {
    pub fn new(doc: Arc<Document>, id: NodeId, attr: Option<usize>) -> NodeRef {
        NodeRef { doc, id, attr }
    }

    pub fn document(doc: Arc<Document>) -> NodeRef {
        let id = doc.root;
        NodeRef { doc, id, attr: None }
    }

    pub fn from_attr(doc: Arc<Document>, attr_idx: usize) -> NodeRef {
        let owner = doc.attrs[attr_idx].owner;
        NodeRef {
            doc,
            id: owner,
            attr: Some(attr_idx),
        }
    }

    pub fn node(&self) -> &Node {
        &self.doc.nodes[self.id]
    }

    pub fn kind(&self) -> NodeKindTag {
        if self.attr.is_some() {
            NodeKindTag::Text // not used; use is_attribute
        } else {
            self.node().kind
        }
    }

    pub fn is_attribute(&self) -> bool {
        self.attr.is_some()
    }

    pub fn is_document(&self) -> bool {
        self.attr.is_none() && self.node().kind == NodeKindTag::Document
    }

    pub fn is_element(&self) -> bool {
        self.attr.is_none() && self.node().kind == NodeKindTag::Element
    }

    pub fn is_text(&self) -> bool {
        self.attr.is_none() && self.node().kind == NodeKindTag::Text
    }

    pub fn is_comment(&self) -> bool {
        self.attr.is_none() && self.node().kind == NodeKindTag::Comment
    }

    pub fn is_pi(&self) -> bool {
        self.attr.is_none() && self.node().kind == NodeKindTag::ProcessingInstruction
    }

    pub fn is_doctype(&self) -> bool {
        self.attr.is_none() && self.node().kind == NodeKindTag::Doctype
    }

    pub fn attribute(&self) -> Option<&Attribute> {
        self.attr.map(|i| &self.doc.attrs[i])
    }

    /// Qualified name (`prefix:local` for prefixed names).
    pub fn name(&self) -> String {
        if let Some(a) = self.attribute() {
            return a.name.clone();
        }
        self.node().name.clone()
    }

    pub fn local_name(&self) -> String {
        if let Some(a) = self.attribute() {
            return split_qname(&a.name).1;
        }
        let n = self.node();
        match n.kind {
            NodeKindTag::Element => split_qname(&n.name).1,
            NodeKindTag::ProcessingInstruction => n.name.clone(),
            _ => String::new(),
        }
    }

    pub fn namespace(&self) -> Option<String> {
        if let Some(a) = self.attribute() {
            return a.namespace.clone();
        }
        self.node().namespace.clone()
    }

    pub fn parent(&self) -> Option<NodeRef> {
        if let Some(a) = self.attribute() {
            return Some(NodeRef {
                doc: self.doc.clone(),
                id: a.owner,
                attr: None,
            });
        }
        self.node().parent.map(|p| NodeRef {
            doc: self.doc.clone(),
            id: p,
            attr: None,
        })
    }

    pub fn owner_element(&self) -> Option<NodeRef> {
        self.attribute().map(|a| NodeRef {
            doc: self.doc.clone(),
            id: a.owner,
            attr: None,
        })
    }

    pub fn root(&self) -> NodeRef {
        let mut n = self.clone();
        while let Some(p) = n.parent() {
            n = p;
        }
        n
    }

    pub fn children(&self) -> Vec<NodeRef> {
        if self.attr.is_some() {
            return Vec::new();
        }
        self.node()
            .children
            .iter()
            .map(|id| NodeRef {
                doc: self.doc.clone(),
                id: *id,
                attr: None,
            })
            .collect()
    }

    pub fn attr_nodes(&self) -> Vec<NodeRef> {
        if self.attr.is_some() {
            return Vec::new();
        }
        self.node()
            .attrs
            .iter()
            .map(|i| NodeRef {
                doc: self.doc.clone(),
                id: self.id,
                attr: Some(*i),
            })
            .collect()
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        if self.attr.is_some() {
            return None;
        }
        let ci = self.doc.format == InputFormat::Html || self.doc.content_type.as_deref().unwrap_or("").contains("html");
        for &idx in &self.node().attrs {
            let a = &self.doc.attrs[idx];
            if a.name == name || (ci && a.name.eq_ignore_ascii_case(name)) {
                return Some(&a.value);
            }
        }
        None
    }

    pub fn attr_ci(&self, name: &str) -> Option<&str> {
        if self.attr.is_some() {
            return None;
        }
        self.node().attrs.iter().find_map(|idx| {
            let a = &self.doc.attrs[*idx];
            if a.name.eq_ignore_ascii_case(name) {
                Some(a.value.as_str())
            } else {
                None
            }
        })
    }

    pub fn attr_node(&self, name: &str) -> Option<NodeRef> {
        if self.attr.is_some() {
            return None;
        }
        let ci = self.doc.format == InputFormat::Html;
        self.node().attrs.iter().find_map(|idx| {
            let a = &self.doc.attrs[*idx];
            if a.name == name || (ci && a.name.eq_ignore_ascii_case(name)) {
                Some(NodeRef {
                    doc: self.doc.clone(),
                    id: self.id,
                    attr: Some(*idx),
                })
            } else {
                None
            }
        })
    }

    /// XPath string value.
    pub fn string_value(&self) -> String {
        if let Some(a) = self.attribute() {
            return a.value.clone();
        }
        match self.node().kind {
            NodeKindTag::Document | NodeKindTag::Element => {
                let mut out = String::new();
                self.collect_text(&mut out);
                out
            }
            NodeKindTag::Text | NodeKindTag::Comment | NodeKindTag::ProcessingInstruction => {
                self.node().value.clone()
            }
            NodeKindTag::Doctype => self.node().name.clone(),
        }
    }

    fn collect_text(&self, out: &mut String) {
        match self.node().kind {
            NodeKindTag::Text => out.push_str(&self.node().value),
            NodeKindTag::Element | NodeKindTag::Document => {
                for child in self.node().children.iter() {
                    let nr = NodeRef {
                        doc: self.doc.clone(),
                        id: *child,
                        attr: None,
                    };
                    nr.collect_text(out);
                }
            }
            _ => {}
        }
    }

    /// All descendants including self in document order.
    pub fn descendants_or_self(&self) -> Vec<NodeRef> {
        let mut out = Vec::new();
        if self.attr.is_some() {
            out.push(self.clone());
            return out;
        }
        let mut stack = vec![self.clone()];
        while let Some(n) = stack.pop() {
            out.push(n.clone());
            let children = n.children();
            for c in children.into_iter().rev() {
                stack.push(c);
            }
        }
        out
    }

    pub fn descendants(&self) -> Vec<NodeRef> {
        let mut out = self.descendants_or_self();
        if !out.is_empty() {
            out.remove(0);
        }
        out
    }

    pub fn has_children(&self) -> bool {
        self.attr.is_none() && !self.node().children.is_empty()
    }

    /// Document order comparison key.
    pub fn order_key(&self) -> (u64, u64, usize) {
        if let Some(a) = self.attr {
            (self.doc.seq, self.node().order, a + 1)
        } else {
            (self.doc.seq, self.node().order, 0)
        }
    }

    pub fn same_document(&self, other: &NodeRef) -> bool {
        self.doc.seq == other.doc.seq
    }

    pub fn format(&self) -> InputFormat {
        self.doc.format
    }

    /// Serialize this node as XML (including the node itself).
    pub fn outer_xml(&self) -> String {
        if let Some(a) = self.attribute() {
            return format!(
                "{}={} ",
                a.name,
                quote_xml_attr(&a.value)
            )
            .trim_end()
            .to_string();
        }
        let mut out = String::new();
        serialize_node_xml(&self.doc, self.id, &mut out, false, 0);
        out
    }

    pub fn inner_xml(&self) -> String {
        if let Some(a) = self.attribute() {
            return a.value.clone();
        }
        let mut out = String::new();
        for &c in &self.node().children {
            serialize_node_xml(&self.doc, c, &mut out, false, 0);
        }
        out
    }

    pub fn outer_html(&self) -> String {
        if let Some(a) = self.attribute() {
            return format!("{}=\"{}\"", a.name, escape_attr(&a.value));
        }
        let mut out = String::new();
        serialize_node_html(&self.doc, self.id, &mut out, false, 0);
        out
    }

    pub fn inner_html(&self) -> String {
        if let Some(a) = self.attribute() {
            return a.value.clone();
        }
        let mut out = String::new();
        for &c in &self.node().children {
            serialize_node_html(&self.doc, c, &mut out, false, 0);
        }
        out
    }

    /// Serialize a document node's children as XML, including doctype.
    pub fn document_xml(&self) -> String {
        let mut out = String::new();
        for &c in &self.doc.nodes[self.doc.root].children {
            serialize_node_xml(&self.doc, c, &mut out, false, 0);
        }
        out
    }

    pub fn document_html(&self) -> String {
        let mut out = String::new();
        let doc = &self.doc;
        // Emit the HTML doctype once before the root html element.
        let has_html_root = doc.nodes[doc.root].children.iter().any(|c| {
            let n = &doc.nodes[*c];
            n.kind == NodeKindTag::Element && n.name.eq_ignore_ascii_case("html")
        });
        if has_html_root {
            out.push_str("<!DOCTYPE html>\n");
        }
        for &c in &doc.nodes[doc.root].children {
            let n = &doc.nodes[c];
            if has_html_root && n.kind == NodeKindTag::Doctype {
                continue;
            }
            serialize_node_html(doc, c, &mut out, false, 0);
        }
        out
    }
}

pub fn split_qname(name: &str) -> (Option<String>, String) {
    if let Some(pos) = name.find(':') {
        if pos > 0 && pos + 1 < name.len() {
            return (Some(name[..pos].to_string()), name[pos + 1..].to_string());
        }
    }
    (None, name.to_string())
}

/// Conservative XML 1.0 Name check used for dynamically constructed element
/// and attribute names before they reach the serializer.
pub fn is_valid_xml_name(name: &str) -> bool {
    let mut parts = name.split(':');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || parts.clone().count() > 1 {
        return false;
    }
    for part in std::iter::once(first).chain(parts) {
        let mut chars = part.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !(first == '_' || first.is_alphabetic()) {
            return false;
        }
        if !chars.all(|c| c == '_' || c == '-' || c == '.' || c.is_alphanumeric()) {
            return false;
        }
    }
    true
}

fn safe_comment_text(value: &str) -> String {
    let mut safe = value.replace("--", "- -");
    if safe.ends_with('-') {
        safe.push(' ');
    }
    safe
}

fn safe_pi_data(value: &str) -> String {
    value.replace("?>", "? >")
}

pub fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// XML (not HTML) text serialization. Upstream Xidel escapes quotes inside
/// element text as well; this is visible when the HTML parser has produced a
/// text node for an XML output document.
fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn escape_attr(s: &str) -> String {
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

pub fn quote_xml_attr(s: &str) -> String {
    format!("\"{}\"", escape_attr(s))
}

fn is_void_html(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta"
            | "param" | "source" | "track" | "wbr"
    )
}

fn is_raw_text_html(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "script" | "style")
}

fn serialize_node_xml(doc: &Document, id: NodeId, out: &mut String, pretty: bool, depth: usize) {
    let node = &doc.nodes[id];
    match node.kind {
        NodeKindTag::Document => {
            for &c in &node.children {
                serialize_node_xml(doc, c, out, pretty, depth);
            }
        }
        NodeKindTag::Doctype => {
            out.push_str("<!DOCTYPE ");
            out.push_str(&node.name);
            if let Some(pubid) = &node.public_id {
                if !pubid.is_empty() {
                    out.push_str(" PUBLIC ");
                    out.push_str(&quote_xml_attr(pubid));
                    if let Some(sysid) = &node.system_id {
                        out.push(' ');
                        out.push_str(&quote_xml_attr(sysid));
                    }
                }
            } else if let Some(sysid) = &node.system_id {
                if !sysid.is_empty() {
                    out.push_str(" SYSTEM ");
                    out.push_str(&quote_xml_attr(sysid));
                }
            }
            out.push('>');
            if pretty {
                out.push('\n');
            }
        }
        NodeKindTag::Text => {
            out.push_str(&escape_xml_text(&node.value));
        }
        NodeKindTag::Comment => {
            out.push_str("<!--");
            out.push_str(&safe_comment_text(&node.value));
            out.push_str("-->");
        }
        NodeKindTag::ProcessingInstruction => {
            out.push_str("<?");
            out.push_str(&node.name);
            if !node.value.is_empty() {
                out.push(' ');
                out.push_str(&safe_pi_data(&node.value));
            }
            out.push_str("?>");
        }
        NodeKindTag::Element => {
            if pretty && is_element_only_parent(doc, id) && depth > 0 {
                for _ in 0..depth {
                    out.push_str("  ");
                }
            }
            out.push('<');
            out.push_str(&node.name);
            for &ai in &node.attrs {
                let a = &doc.attrs[ai];
                out.push(' ');
                out.push_str(&a.name);
                out.push_str("=\"");
                out.push_str(&escape_attr(&a.value));
                out.push('"');
            }
            let has_children = !node.children.is_empty();
            if !has_children {
                out.push_str("/>");
            } else {
                out.push('>');
                let block = pretty && (is_element_only_parent(doc, id) || node.children.iter().any(|c| {
                    let ch = &doc.nodes[*c];
                    ch.kind == NodeKindTag::Element && !ch.children.is_empty()
                }));
                if block && is_element_only_parent(doc, id) {
                    out.push('\n');
                }
                for &c in &node.children {
                    serialize_node_xml(doc, c, out, pretty, depth + 1);
                }
                if block && is_element_only_parent(doc, id) {
                    for _ in 0..depth {
                        out.push_str("  ");
                    }
                    out.push('\n');
                }
                out.push_str("</");
                out.push_str(&node.name);
                out.push('>');
            }
            if pretty && depth == 0 {
                // caller controls top-level separators
            }
        }
    }
}

fn is_element_only_parent(doc: &Document, id: NodeId) -> bool {
    let node = &doc.nodes[id];
    if node.kind != NodeKindTag::Element || node.children.is_empty() {
        return false;
    }
    node.children
        .iter()
        .all(|c| doc.nodes[*c].kind == NodeKindTag::Element)
}

fn serialize_node_html(doc: &Document, id: NodeId, out: &mut String, pretty: bool, depth: usize) {
    let node = &doc.nodes[id];
    match node.kind {
        NodeKindTag::Document => {
            for &c in &node.children {
                serialize_node_html(doc, c, out, pretty, depth);
            }
        }
        NodeKindTag::Doctype => {
            out.push_str("<!DOCTYPE ");
            out.push_str(&node.name);
            out.push('>');
            if pretty {
                out.push('\n');
            }
        }
        NodeKindTag::Text => {
            out.push_str(&escape_text(&node.value));
        }
        NodeKindTag::Comment => {
            out.push_str("<!--");
            out.push_str(&safe_comment_text(&node.value));
            out.push_str("-->");
        }
        NodeKindTag::ProcessingInstruction => {
            out.push_str("<?");
            out.push_str(&node.name);
            if !node.value.is_empty() {
                out.push(' ');
                out.push_str(&safe_pi_data(&node.value));
            }
            out.push_str("?>");
        }
        NodeKindTag::Element => {
            let lname = split_qname(&node.name).1;
            if pretty && depth > 0 && is_element_only_parent(doc, id) {
                for _ in 0..depth {
                    out.push_str("  ");
                }
            }
            out.push('<');
            out.push_str(&node.name);
            for &ai in &node.attrs {
                let a = &doc.attrs[ai];
                // xmlns declarations generated by the HTML parser are not
                // normally useful in HTML output; only emit explicit ones.
                if a.name.starts_with("xmlns") {
                    continue;
                }
                out.push(' ');
                out.push_str(&a.name);
                out.push_str("=\"");
                out.push_str(&escape_attr(&a.value));
                out.push('"');
            }
            out.push('>');
            if is_void_html(&lname) {
                return;
            }
            let raw_text = is_raw_text_html(&lname);
            for &c in &node.children {
                let ch = &doc.nodes[c];
                if raw_text && ch.kind == NodeKindTag::Text {
                    out.push_str(&ch.value);
                } else {
                    serialize_node_html(doc, c, out, pretty, depth + 1);
                }
            }
            if pretty && is_element_only_parent(doc, id) {
                out.push('\n');
                for _ in 0..depth {
                    out.push_str("  ");
                }
            }
            out.push_str("</");
            out.push_str(&node.name);
            out.push('>');
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

fn convert_handle(handle: &Handle, doc: &mut Document, parent: Option<NodeId>) -> Option<NodeId> {
    match &handle.data {
        NodeData::Document => {
            let children: Vec<Handle> = handle.children.borrow().clone();
            for ch in children {
                convert_handle(&ch, doc, parent);
            }
            None
        }
        NodeData::Doctype {
            name,
            public_id,
            system_id,
        } => {
            let id = doc.push_node(NodeKindTag::Doctype, &name.to_string(), "");
            doc.nodes[id].public_id = Some(public_id.to_string());
            doc.nodes[id].system_id = Some(system_id.to_string());
            if let Some(p) = parent {
                doc.append_child(p, id);
            }
            Some(id)
        }
        NodeData::Text { contents } => {
            let text = contents.borrow().to_string();
            if let Some(p) = parent {
                if !text.is_empty() {
                    doc.append_text(p, &text);
                    return doc.nodes[p].children.last().copied();
                }
            }
            None
        }
        NodeData::Comment { contents } => {
            let value = contents.to_string();
            // XML-style processing instructions in HTML (for example
            // `<?php ...?>`) are exposed by html5ever as bogus comments.  The
            // upstream HTML parser drops these; real comments are kept.
            if value.starts_with('?') {
                return None;
            }
            let id = doc.push_node(NodeKindTag::Comment, "#comment", &value);
            if let Some(p) = parent {
                doc.append_child(p, id);
            }
            Some(id)
        }
        NodeData::ProcessingInstruction { target, contents } => {
            let id = doc.push_node(
                NodeKindTag::ProcessingInstruction,
                &target.to_string(),
                &contents.to_string(),
            );
            if let Some(p) = parent {
                doc.append_child(p, id);
            }
            Some(id)
        }
        NodeData::Element { name, attrs, .. } => {
            let local = name.local.to_string();
            let prefix = name
                .prefix
                .as_ref()
                .map(|p| p.to_string())
                .unwrap_or_default();
            let ns = name.ns.to_string();
            let qname = if prefix.is_empty() {
                local.clone()
            } else {
                format!("{}:{}", prefix, local)
            };
            let id = doc.push_node(NodeKindTag::Element, &qname, "");
            if !prefix.is_empty() {
                doc.nodes[id].prefix = Some(prefix);
            }
            if !ns.is_empty() {
                doc.nodes[id].namespace = Some(ns);
            }
            if let Some(p) = parent {
                doc.append_child(p, id);
            }
            let attr_list = attrs.borrow();
            for a in attr_list.iter() {
                let ap = a
                    .name
                    .prefix
                    .as_ref()
                    .map(|p| p.to_string())
                    .unwrap_or_default();
                let alocal = a.name.local.to_string();
                let aname = if ap.is_empty() {
                    alocal
                } else {
                    format!("{}:{}", ap, alocal)
                };
                let idx = doc.add_attribute(id, &aname, &a.value);
                if !ap.is_empty() {
                    doc.attrs[idx].prefix = Some(ap);
                }
                let ans = a.name.ns.to_string();
                if !ans.is_empty() {
                    doc.attrs[idx].namespace = Some(ans);
                }
            }
            let children: Vec<Handle> = handle.children.borrow().clone();
            for ch in children {
                convert_handle(&ch, doc, Some(id));
            }
            Some(id)
        }
    }
}

pub fn parse_html_document(content: &str, url: Option<String>, format: InputFormat) -> Arc<Document> {
    let dom: RcDom = parse_document(RcDom::default(), ParseOpts::default())
        .one(content);
    let mut doc = Document::new(format, content, url);
    let root = doc.root;
    let children: Vec<Handle> = dom.document.children.borrow().clone();
    for ch in children {
        convert_handle(&ch, &mut doc, Some(root));
    }
    doc.finalize_order();
    doc.freeze()
}

/// Parse an HTML fragment, unwrapping the synthetic html/head/body wrapper.
pub fn parse_html_fragment(content: &str, url: Option<String>, format: InputFormat) -> Arc<Document> {
    let dom: RcDom = parse_document(RcDom::default(), ParseOpts::default()).one(content);
    let mut doc = Document::new(format, content, url);
    let root = doc.root;
    let html_children: Vec<Handle> = dom.document.children.borrow().clone();
    for ch in html_children {
        if let NodeData::Element { name, .. } = &ch.data {
            if name.local.as_ref().eq_ignore_ascii_case("html") {
                let children: Vec<Handle> = ch.children.borrow().clone();
                for c in children {
                    let is_body = matches!(&c.data, NodeData::Element { name, .. } if name.local.as_ref().eq_ignore_ascii_case("body"));
                    if is_body {
                        let body_children: Vec<Handle> = c.children.borrow().clone();
                        for bc in body_children {
                            convert_handle(&bc, &mut doc, Some(root));
                        }
                    }
                }
                if doc.nodes[root].children.is_empty() {
                    if let Some(c) = ch.children.borrow().iter().find(|c| {
                        matches!(&c.data, NodeData::Element { name, .. } if name.local.as_ref().eq_ignore_ascii_case("body"))
                    }) {
                        let body_children: Vec<Handle> = c.children.borrow().clone();
                        for bc in body_children {
                            convert_handle(&bc, &mut doc, Some(root));
                        }
                    }
                }
                break;
            }
        }
    }
    if doc.nodes[root].children.is_empty() {
        // Parsing can put a single <title> in head; reparse with a wrapper and
        // take the wrapper's children.
        let wrapped = format!("<rxidel-fragment>{}</rxidel-fragment>", content);
        let dom = parse_document(RcDom::default(), ParseOpts::default()).one(wrapped.as_str());
        if let Some(froot) = find_first_element(&dom.document, "rxidel-fragment") {
            let children: Vec<Handle> = froot.children.borrow().clone();
            for c in children {
                convert_handle(&c, &mut doc, Some(root));
            }
        }
    }
    doc.finalize_order();
    doc.freeze()
}

fn find_first_element(h: &Handle, local: &str) -> Option<Handle> {
    if let NodeData::Element { name, .. } = &h.data {
        if name.local.as_ref().eq_ignore_ascii_case(local) {
            return Some(h.clone());
        }
    }
    let children: Vec<Handle> = h.children.borrow().clone();
    for c in children {
        if let Some(found) = find_first_element(&c, local) {
            return Some(found);
        }
    }
    None
}

#[derive(Debug)]
pub struct XmlParseError(pub String);

/// Hard limits for attacker-controlled XML. They are deliberately generous
/// for normal documents but prevent unbounded DOM growth, stack exhaustion and
/// entity-expansion bombs.
pub const MAX_XML_INPUT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_XML_DEPTH: usize = 512;
pub const MAX_XML_NODES: usize = 1_000_000;
pub const MAX_XML_ATTRIBUTES: usize = 200_000;
const MAX_XML_ATTRIBUTES_PER_ELEMENT: usize = 10_000;
const MAX_DTD_BYTES: usize = 1024 * 1024;
const MAX_DTD_ENTITIES: usize = 1024;
const MAX_ENTITY_EXPANSION_DEPTH: usize = 16;
const MAX_ENTITY_EXPANSION_BYTES: usize = 4 * 1024 * 1024;
const MAX_ENTITY_EXPANSIONS: usize = 100_000;

impl XmlParseError {
    fn resource(message: impl Into<String>) -> XmlParseError {
        XmlParseError(format!("resource limit exceeded: {}", message.into()))
    }

    fn unsafe_dtd(message: impl Into<String>) -> XmlParseError {
        XmlParseError(format!("unsafe XML: {}", message.into()))
    }

    /// Security rejections must not be hidden by the tolerant HTML fallback.
    pub fn is_security_error(&self) -> bool {
        self.0.starts_with("unsafe XML:") || self.0.starts_with("resource limit exceeded:")
    }
}

impl std::fmt::Display for XmlParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "XML parse error: {}", self.0)
    }
}

pub fn resolve_entity(name: &str) -> Option<char> {
    if let Some(rest) = name.strip_prefix('#') {
        let code = if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            rest.parse::<u32>().ok()
        }?;
        return char::from_u32(code);
    }
    Some(match name {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "auml" => 'ä',
        "uuml" => 'ü',
        "ouml" => 'ö',
        "Auml" => 'Ä',
        "Uuml" => 'Ü',
        "Ouml" => 'Ö',
        "szlig" => 'ß',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "middot" => '·',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "sect" => '§',
        "deg" => '°',
        "plusmn" => '±',
        "times" => '×',
        "divide" => '÷',
        "bull" => '•',
        "rarr" => '→',
        "larr" => '←',
        "uarr" => '↑',
        "darr" => '↓',
        "eacute" => 'é',
        "egrave" => 'è',
        "agrave" => 'à',
        "ccedil" => 'ç',
        "iacute" => 'í',
        "oacute" => 'ó',
        "uacute" => 'ú',
        "ntilde" => 'ñ',
        "Eacute" => 'É',
        _ => return None,
    })
}

fn doctype_declaration(content: &str) -> Result<Option<&str>, XmlParseError> {
    let Some(start) = content.find("<!DOCTYPE") else {
        return Ok(None);
    };
    let bytes = content.as_bytes();
    let mut quote = None;
    let mut bracket_depth = 0usize;
    for (index, &byte) in bytes.iter().enumerate().skip(start + 9) {
        if let Some(q) = quote {
            if byte == q {
                quote = None;
            }
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = Some(byte),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'>' if bracket_depth == 0 => return Ok(Some(&content[start..=index])),
            _ => {}
        }
    }
    Err(XmlParseError("unterminated DOCTYPE declaration".into()))
}

fn extract_dtd_entities(content: &str) -> Result<HashMap<String, String>, XmlParseError> {
    let mut entities = HashMap::new();
    let Some(doctype) = doctype_declaration(content)? else {
        return Ok(entities);
    };
    if doctype.len() > MAX_DTD_BYTES {
        return Err(XmlParseError::resource(format!(
            "DOCTYPE declaration exceeds {} bytes",
            MAX_DTD_BYTES
        )));
    }
    let subset_start = doctype.find('[');
    let header_end = subset_start.unwrap_or(doctype.len());
    let header_upper = doctype[..header_end].to_ascii_uppercase();
    if header_upper.contains(" SYSTEM") || header_upper.contains(" PUBLIC") {
        return Err(XmlParseError::unsafe_dtd(
            "external DTD subsets are not allowed",
        ));
    }
    let Some(subset_start) = subset_start else {
        return Ok(entities);
    };
    let close = doctype.rfind(']').ok_or_else(|| {
        XmlParseError::unsafe_dtd("malformed internal DTD subset")
    })?;
    if close < subset_start {
        return Err(XmlParseError::unsafe_dtd("malformed internal DTD subset"));
    }
    let subset = &doctype[subset_start + 1..close];
    let mut cursor = 0usize;
    while let Some(relative) = subset[cursor..].find("<!ENTITY") {
        let declaration_start = cursor + relative;
        let rest = &subset[declaration_start + 8..];
        let bytes = rest.as_bytes();
        let mut quote = None;
        let mut declaration_end = None;
        for (index, &byte) in bytes.iter().enumerate() {
            if let Some(q) = quote {
                if byte == q {
                    quote = None;
                }
            } else if byte == b'"' || byte == b'\'' {
                quote = Some(byte);
            } else if byte == b'>' {
                declaration_end = Some(index);
                break;
            }
        }
        let Some(declaration_end) = declaration_end else {
            return Err(XmlParseError::unsafe_dtd("unterminated ENTITY declaration"));
        };
        let body = rest[..declaration_end].trim();
        if body.starts_with('%') {
            return Err(XmlParseError::unsafe_dtd(
                "parameter entities are not allowed",
            ));
        }
        let Some(name_end) = body.find(char::is_whitespace) else {
            return Err(XmlParseError::unsafe_dtd("malformed ENTITY declaration"));
        };
        let name = &body[..name_end];
        if name.is_empty() {
            return Err(XmlParseError::unsafe_dtd("ENTITY without a name"));
        }
        let after = body[name_end..].trim_start();
        let quote = match after.as_bytes().first().copied() {
            Some(b'"') => '"',
            Some(b'\'') => '\'',
            Some(_) => {
                return Err(XmlParseError::unsafe_dtd(format!(
                    "external entity `{}` is not allowed",
                    name
                )))
            }
            None => return Err(XmlParseError::unsafe_dtd("malformed ENTITY declaration")),
        };
        let Some(value_end) = after[1..].find(quote) else {
            return Err(XmlParseError::unsafe_dtd("unterminated entity value"));
        };
        if entities.len() >= MAX_DTD_ENTITIES {
            return Err(XmlParseError::resource(format!(
                "more than {} DTD entities",
                MAX_DTD_ENTITIES
            )));
        }
        entities.insert(name.to_string(), after[1..1 + value_end].to_string());
        cursor = declaration_start + 8 + declaration_end + 1;
    }
    Ok(entities)
}

struct EntityBudget {
    remaining_bytes: usize,
    remaining_expansions: usize,
}

impl EntityBudget {
    fn new() -> EntityBudget {
        EntityBudget {
            remaining_bytes: MAX_ENTITY_EXPANSION_BYTES,
            remaining_expansions: MAX_ENTITY_EXPANSIONS,
        }
    }

    fn take_bytes(&mut self, bytes: usize) -> Result<(), XmlParseError> {
        if bytes > self.remaining_bytes {
            return Err(XmlParseError::resource(format!(
                "entity expansion exceeds {} bytes",
                MAX_ENTITY_EXPANSION_BYTES
            )));
        }
        self.remaining_bytes -= bytes;
        Ok(())
    }
}

fn expand_dtd_entity(
    name: &str,
    entities: &HashMap<String, String>,
    depth: usize,
    budget: &mut EntityBudget,
) -> Result<Option<String>, XmlParseError> {
    if depth > MAX_ENTITY_EXPANSION_DEPTH {
        return Err(XmlParseError::resource(format!(
            "entity nesting exceeds {} levels",
            MAX_ENTITY_EXPANSION_DEPTH
        )));
    }
    let Some(value) = entities.get(name) else {
        return Ok(None);
    };
    if budget.remaining_expansions == 0 {
        return Err(XmlParseError::resource(format!(
            "more than {} entity expansions",
            MAX_ENTITY_EXPANSIONS
        )));
    }
    budget.remaining_expansions -= 1;
    let mut out = String::new();
    let mut i = 0usize;
    while i < value.len() {
        if value.as_bytes()[i] == b'&' {
            if let Some(semi) = value[i..].find(';') {
                let ent = &value[i + 1..i + semi];
                if let Some(c) = resolve_entity(ent) {
                    budget.take_bytes(c.len_utf8())?;
                    out.push(c);
                    i += semi + 1;
                    continue;
                }
                if let Some(inner) = expand_dtd_entity(ent, entities, depth + 1, budget)? {
                    budget.take_bytes(inner.len())?;
                    out.push_str(&inner);
                    i += semi + 1;
                    continue;
                }
            }
        }
        let ch = value[i..].chars().next().unwrap();
        budget.take_bytes(ch.len_utf8())?;
        out.push(ch);
        i += ch.len_utf8();
    }
    Ok(Some(out))
}

/// Options for the XML parser that are controlled by the selected input
/// format. The upstream `xml`/`auto` format still uses an HTML parser and does
/// not expand DTD entities, while `xml-strict` uses the validating parser and
/// normalizes leading processing-instruction whitespace.
#[derive(Clone, Copy, Debug)]
pub struct XmlParseOptions {
    pub expand_dtd: bool,
    pub preserve_root_whitespace: bool,
    pub normalize_pi: bool,
}

impl Default for XmlParseOptions {
    fn default() -> Self {
        XmlParseOptions {
            expand_dtd: true,
            preserve_root_whitespace: false,
            normalize_pi: false,
        }
    }
}

/// Strict XML parse. Returns an error for malformed XML. Unknown entities are
/// preserved as text (the fallback HTML parser can be used by callers).
pub fn parse_xml_document(content: &str, url: Option<String>, format: InputFormat) -> Result<Arc<Document>, XmlParseError> {
    parse_xml_document_with_options(content, url, format, XmlParseOptions::default())
}

fn xml_namespace_scope(
    parent: &HashMap<String, String>,
    attrs: &[(String, String)],
) -> HashMap<String, String> {
    let mut scope = parent.clone();
    for (key, value) in attrs {
        if key == "xmlns" {
            if value.is_empty() {
                scope.remove("");
            } else {
                scope.insert(String::new(), value.clone());
            }
        } else if let Some(prefix) = key.strip_prefix("xmlns:") {
            if value.is_empty() {
                scope.remove(prefix);
            } else {
                scope.insert(prefix.to_string(), value.clone());
            }
        }
    }
    scope
}

fn xml_element_namespace(scope: &HashMap<String, String>, qname: &str) -> Option<String> {
    let (prefix, _) = split_qname(qname);
    let key = prefix.unwrap_or_default();
    scope.get(&key).cloned().filter(|uri| !uri.is_empty())
}

fn xml_attribute_namespace(scope: &HashMap<String, String>, qname: &str) -> Option<String> {
    let (prefix, _) = split_qname(qname);
    let prefix = prefix?;
    scope.get(&prefix).cloned().filter(|uri| !uri.is_empty())
}

pub fn parse_xml_document_with_options(
    content: &str,
    url: Option<String>,
    format: InputFormat,
    options: XmlParseOptions,
) -> Result<Arc<Document>, XmlParseError> {
    if content.len() > MAX_XML_INPUT_BYTES {
        return Err(XmlParseError::resource(format!(
            "XML input exceeds {} bytes",
            MAX_XML_INPUT_BYTES
        )));
    }
    // Always inspect a present DOCTYPE, even when expansion is disabled, so
    // external entity/subset declarations are rejected consistently instead
    // of silently reaching the tolerant parser.
    let all_dtd_entities = extract_dtd_entities(content)?;
    let dtd_entities = if options.expand_dtd {
        all_dtd_entities
    } else {
        HashMap::new()
    };
    let mut entity_budget = EntityBudget::new();
    let mut reader = Reader::from_str(content);
    reader.config_mut().trim_text(false);
    reader.config_mut().expand_empty_elements = false;
    let mut doc = Document::new(format, content, url);
    let mut stack: Vec<NodeId> = vec![doc.root];
    let mut ns_stack: Vec<HashMap<String, String>> = vec![{
        let mut base = HashMap::new();
        base.insert(
            "xml".to_string(),
            "http://www.w3.org/XML/1998/namespace".to_string(),
        );
        base
    }];
    let mut saw_root = false;
    loop {
        let ev = reader
            .read_event()
            .map_err(|e| XmlParseError(e.to_string()))?;
        match ev {
            Event::Start(e) => {
                if stack.len() > MAX_XML_DEPTH {
                    return Err(XmlParseError::resource(format!(
                        "XML nesting exceeds {} elements",
                        MAX_XML_DEPTH
                    )));
                }
                let name_bytes = e.name();
                let qname = String::from_utf8_lossy(name_bytes.as_ref()).to_string();
                let attrs: Vec<(String, String)> = e
                    .attributes()
                    .with_checks(false)
                    .filter_map(|a| a.ok())
                    .map(|a| {
                        let k = String::from_utf8_lossy(a.key.as_ref()).to_string();
                        let v = a
                            .unescape_value()
                            .map(|v| v.into_owned())
                            .unwrap_or_else(|_| {
                                String::from_utf8_lossy(&a.value).to_string()
                            });
                        (k, v)
                    })
                    .collect();
                if attrs.len() > MAX_XML_ATTRIBUTES_PER_ELEMENT {
                    return Err(XmlParseError::resource(format!(
                        "element has more than {} attributes",
                        MAX_XML_ATTRIBUTES_PER_ELEMENT
                    )));
                }
                let scope = xml_namespace_scope(ns_stack.last().unwrap(), &attrs);
                let (prefix, _local) = split_qname(&qname);
                let id = doc.push_node(NodeKindTag::Element, &qname, "");
                if let Some(p) = prefix {
                    doc.nodes[id].prefix = Some(p);
                }
                doc.nodes[id].namespace = xml_element_namespace(&scope, &qname);
                let parent = *stack.last().unwrap();
                doc.append_child(parent, id);
                if parent == doc.root {
                    saw_root = true;
                }
                for (k, v) in attrs {
                    let idx = doc.add_attribute(id, &k, &v);
                    if !k.starts_with("xmlns") {
                        doc.attrs[idx].namespace = xml_attribute_namespace(&scope, &k);
                    }
                }
                stack.push(id);
                ns_stack.push(scope);
            }
            Event::Empty(e) => {
                let name_bytes = e.name();
                let qname = String::from_utf8_lossy(name_bytes.as_ref()).to_string();
                let attrs: Vec<(String, String)> = e
                    .attributes()
                    .with_checks(false)
                    .filter_map(|a| a.ok())
                    .map(|a| {
                        let k = String::from_utf8_lossy(a.key.as_ref()).to_string();
                        let v = a
                            .unescape_value()
                            .map(|v| v.into_owned())
                            .unwrap_or_else(|_| {
                                String::from_utf8_lossy(&a.value).to_string()
                            });
                        (k, v)
                    })
                    .collect();
                if attrs.len() > MAX_XML_ATTRIBUTES_PER_ELEMENT {
                    return Err(XmlParseError::resource(format!(
                        "element has more than {} attributes",
                        MAX_XML_ATTRIBUTES_PER_ELEMENT
                    )));
                }
                let scope = xml_namespace_scope(ns_stack.last().unwrap(), &attrs);
                let (prefix, _local) = split_qname(&qname);
                let id = doc.push_node(NodeKindTag::Element, &qname, "");
                if let Some(p) = prefix {
                    doc.nodes[id].prefix = Some(p);
                }
                doc.nodes[id].namespace = xml_element_namespace(&scope, &qname);
                let parent = *stack.last().unwrap();
                doc.append_child(parent, id);
                if parent == doc.root {
                    saw_root = true;
                }
                for (k, v) in attrs {
                    let idx = doc.add_attribute(id, &k, &v);
                    if !k.starts_with("xmlns") {
                        doc.attrs[idx].namespace = xml_attribute_namespace(&scope, &k);
                    }
                }
            }
            Event::End(e) => {
                let qname = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if stack.len() > 1 {
                    // Pop until the matching element (lenient for mismatches).
                    if let Some(pos) = stack
                        .iter()
                        .rposition(|id| doc.nodes[*id].name == qname)
                    {
                        if pos > 0 {
                            stack.truncate(pos);
                        }
                    } else {
                        stack.pop();
                    }
                }
                ns_stack.truncate(stack.len());
            }
            Event::Text(e) => {
                let text = e.decode().map_err(|er| XmlParseError(er.to_string()))?;
                let parent = *stack.last().unwrap();
                if parent == doc.root && text.trim().is_empty() && !options.preserve_root_whitespace {
                    continue;
                }
                doc.append_text(parent, &text);
            }
            Event::CData(e) => {
                let text = String::from_utf8_lossy(e.as_ref()).to_string();
                let parent = *stack.last().unwrap();
                doc.append_text(parent, &text);
            }
            Event::GeneralRef(e) => {
                let name = e.decode().map_err(|er| XmlParseError(er.to_string()))?;
                let text = if let Some(c) = resolve_entity(&name) {
                    c.to_string()
                } else if let Some(expanded) =
                    expand_dtd_entity(&name, &dtd_entities, 0, &mut entity_budget)?
                {
                    expanded
                } else {
                    format!("&{};", name)
                };
                let parent = *stack.last().unwrap();
                doc.append_text(parent, &text);
            }
            Event::Comment(e) => {
                let text = e.decode().map_err(|er| XmlParseError(er.to_string()))?;
                let id = doc.push_node(NodeKindTag::Comment, "#comment", &text);
                let parent = *stack.last().unwrap();
                doc.append_child(parent, id);
            }
            Event::PI(e) => {
                let text = String::from_utf8_lossy(e.as_ref()).to_string();
                let (target, data) = match text.find(char::is_whitespace) {
                    Some(pos) => {
                        let after = &text[pos..];
                        if options.normalize_pi {
                            (&text[..pos], after.trim_start())
                        } else {
                            let first_len = after.chars().next().map(|c| c.len_utf8()).unwrap_or(0);
                            (&text[..pos], &after[first_len..])
                        }
                    }
                    None => (text.as_str(), ""),
                };
                let id = doc.push_node(NodeKindTag::ProcessingInstruction, target, data);
                let parent = *stack.last().unwrap();
                doc.append_child(parent, id);
            }
            Event::Decl(_) => {}
            Event::DocType(_) => {}
            Event::Eof => break,
        }
        if doc.nodes.len() > MAX_XML_NODES || doc.attrs.len() > MAX_XML_ATTRIBUTES {
            return Err(XmlParseError::resource(format!(
                "DOM exceeds limits ({} nodes, {} attributes)",
                MAX_XML_NODES, MAX_XML_ATTRIBUTES
            )));
        }
    }
    if !saw_root {
        // Plain text content or an empty document.
        if doc.nodes[doc.root].children.is_empty() {
            let trimmed = content.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('<') {
                doc.append_text(doc.root, content);
            }
        }
    }
    doc.finalize_order();
    Ok(doc.freeze())
}

/// Create a document containing a single element, used by computed XQuery
/// constructors.
pub fn build_element_document(
    name: &str,
    attrs: Vec<(String, String)>,
    content: &[NodeRef],
    raw: &str,
) -> NodeRef {
    let mut doc = Document::new(InputFormat::Xml, raw, None);
    let root = doc.push_node(NodeKindTag::Element, name, "");
    for (k, v) in attrs {
        doc.add_attribute(root, &k, &v);
    }
    for child in content {
        clone_node_into(child, &mut doc, root);
    }
    doc.root = 0;
    // Build a document whose root child is the element, matching parsed docs.
    let docroot = doc.root;
    doc.append_child(docroot, root);
    let _ = docroot;
    doc.finalize_order();
    let frozen = doc.freeze();
    NodeRef {
        doc: frozen.clone(),
        id: root,
        attr: None,
    }
}

/// Deep-clone a node (or attribute value) into `dst` under `parent`.
pub fn clone_node_into(src: &NodeRef, dst: &mut Document, parent: NodeId) -> Option<NodeId> {
    if let Some(a) = src.attribute() {
        // Attributes are handled by the caller for element construction.
        let _ = a;
        return None;
    }
    match src.node().kind {
        NodeKindTag::Document => {
            for c in src.children() {
                clone_node_into(&c, dst, parent);
            }
            None
        }
        NodeKindTag::Element => {
            let id = dst.push_node(NodeKindTag::Element, &src.node().name, "");
            dst.nodes[id].prefix = src.node().prefix.clone();
            dst.nodes[id].namespace = src.node().namespace.clone();
            dst.append_child(parent, id);
            for a in src.attr_nodes() {
                if let Some(at) = a.attribute() {
                    let idx = dst.add_attribute(id, &at.name, &at.value);
                    dst.attrs[idx].prefix = at.prefix.clone();
                    dst.attrs[idx].namespace = at.namespace.clone();
                }
            }
            for c in src.children() {
                clone_node_into(&c, dst, id);
            }
            Some(id)
        }
        NodeKindTag::Text => Some(dst.append_text(parent, &src.node().value)),
        NodeKindTag::Comment => {
            let id = dst.push_node(NodeKindTag::Comment, "#comment", &src.node().value);
            dst.append_child(parent, id);
            Some(id)
        }
        NodeKindTag::ProcessingInstruction => {
            let id = dst.push_node(
                NodeKindTag::ProcessingInstruction,
                &src.node().name,
                &src.node().value,
            );
            dst.append_child(parent, id);
            Some(id)
        }
        NodeKindTag::Doctype => None,
    }
}

/// Remove namespace declarations and namespace annotations from a freshly
/// parsed document (for `--ignore-namespaces`).
pub fn strip_namespaces(doc: Arc<Document>) -> Arc<Document> {
    let mut d = match Arc::try_unwrap(doc) {
        Ok(d) => d,
        Err(arc) => return arc,
    };
    let visible: Vec<Vec<usize>> = d
        .nodes
        .iter()
        .map(|node| {
            node.attrs
                .iter()
                .cloned()
                .filter(|idx| {
                    let n = d.attrs[*idx].name.as_str();
                    !(n == "xmlns" || n.starts_with("xmlns:"))
                })
                .collect()
        })
        .collect();
    for (node, keep) in d.nodes.iter_mut().zip(visible.into_iter()) {
        node.namespace = None;
        node.attrs = keep;
    }
    for attr in d.attrs.iter_mut() {
        attr.namespace = None;
    }
    Arc::new(d)
}

pub fn is_known_html_root(tag: &str) -> bool {
    matches!(
        tag.to_ascii_lowercase().as_str(),
        "html" | "head" | "body" | "title" | "meta" | "link" | "base" | "div" | "span" | "a"
            | "p" | "br" | "hr" | "img" | "ul" | "ol" | "li" | "dl" | "dt" | "dd" | "table"
            | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "caption" | "colgroup" | "col"
            | "form" | "input" | "button" | "select" | "option" | "optgroup" | "textarea"
            | "label" | "fieldset" | "legend" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
            | "header" | "footer" | "main" | "nav" | "section" | "article" | "aside" | "script"
            | "style" | "noscript" | "iframe" | "canvas" | "video" | "audio" | "source"
            | "picture" | "figure" | "figcaption" | "pre" | "code" | "blockquote" | "strong"
            | "em" | "b" | "i" | "u" | "s" | "small" | "sub" | "sup" | "mark" | "template"
    )
}

/// Extract the root element name from raw markup, if any.
pub fn sniff_root_tag(content: &str) -> Option<String> {
    let bytes = content.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'!' {
                if content[i..].starts_with("<!--") {
                    if let Some(end) = content[i + 4..].find("-->") {
                        i += 4 + end + 3;
                        continue;
                    }
                }
                if content[i..].len() >= 9 && content[i..i + 9].eq_ignore_ascii_case("<!doctype") {
                    let after = content[i + 9..].trim_start();
                    if after.len() >= 4 && after[..4].eq_ignore_ascii_case("html") {
                        return Some("html".into());
                    }
                    // Skip the rest of the doctype declaration (including an
                    // optional internal subset) and keep looking for the root.
                    let mut j = i + 2;
                    let bytes2 = content.as_bytes();
                    let mut in_quote: Option<u8> = None;
                    while j < bytes2.len() {
                        let b = bytes2[j];
                        match in_quote {
                            Some(q) => {
                                if b == q {
                                    in_quote = None;
                                }
                            }
                            None => {
                                if b == b'"' || b == b'\'' {
                                    in_quote = Some(b);
                                } else if b == b'>' {
                                    j += 1;
                                    break;
                                }
                            }
                        }
                        j += 1;
                    }
                    i = j;
                    continue;
                }
                return None;
            }
            if i + 1 < bytes.len() && bytes[i + 1] == b'?' {
                if let Some(end) = content[i + 2..].find("?>") {
                    i += 2 + end + 2;
                    continue;
                }
                return None;
            }
            if i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                return None;
            }
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() {
                let c = bytes[end] as char;
                if c.is_whitespace() || c == '>' || c == '/' {
                    break;
                }
                end += 1;
            }
            return Some(content[start..end].to_string());
        } else if !bytes[i].is_ascii_whitespace() {
            return None;
        }
        i += 1;
    }
    None
}
