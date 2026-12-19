//! Pattern matching (Xidel calls these templates).
//!
//! A pattern is a stripped-down excerpt of an HTML/XML document with markers
//! `{expression}` and quantifiers (`+`, `*`, `?`, `{min,max}`).  Matching is
//! structural; marker expressions are evaluated only after a match has been
//! found.

use crate::dom::{resolve_entity, NodeRef};
use crate::runtime::Runtime;
use crate::value::{Item, Sequence};
use crate::xpath::ast::{Axis, Expr, PathBase};
use crate::xpath::eval::{EvalCtx, XError};
use crate::xpath::lexer::find_matching_brace;
use crate::xpath::parser::{parse_expr_source, parse_query};

#[derive(Clone, Debug)]
pub struct Pattern {
    pub units: Vec<PatNode>,
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum PatNode {
    Element(PatElement),
    Marker { expr: Expr },
    Text { parts: Vec<PatTextPart>, policy: TextPolicy },
    If { test: Expr, children: Vec<PatNode> },
    Else { test: Option<Expr>, children: Vec<PatNode> },
    Switch { children: Vec<PatNode>, prioritized: bool },
    SiblingsHeader { id: String, children: Vec<PatNode> },
    SiblingsReplay { id: String, children: Vec<PatNode> },
    Loop { children: Vec<PatNode>, min: usize, max: Option<usize> },
    Read { expr: Expr },
    MatchText(TextMatchSpec),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextPolicyMode {
    /// The historical rxidel behaviour: find the static fragments in order.
    Substring,
    Eq,
    StartsWith,
    EndsWith,
    Contains,
}

#[derive(Clone, Debug)]
pub struct TextPolicy {
    pub mode: TextPolicyMode,
    pub case_sensitive: bool,
}

impl Default for TextPolicy {
    fn default() -> Self {
        TextPolicy {
            mode: TextPolicyMode::Substring,
            case_sensitive: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TextMatchSpec {
    pub starts_with: Option<String>,
    pub ends_with: Option<String>,
    pub contains: Option<String>,
    pub eq: Option<String>,
    pub matches: Option<String>,
    pub list_contains: Option<String>,
    pub case_sensitive: bool,
    pub condition: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct PatElement {
    pub name: String,
    pub attrs: Vec<PatAttr>,
    pub children: Vec<PatNode>,
    pub quant: Quant,
    pub optional: bool,
    pub condition: Option<Expr>,
}

#[derive(Clone, Debug)]
pub enum Quant {
    One,
    Optional,
    ZeroOrMore,
    OneOrMore,
    Range(usize, Option<usize>),
    Exact(usize),
}

#[derive(Clone, Debug)]
pub struct PatAttr {
    pub name: String,
    pub value: PatAttrValue,
}

#[derive(Clone, Debug)]
pub enum PatAttrValue {
    Static(String),
    Mixed(Vec<PatTextPart>),
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum PatTextPart {
    Static(String),
    Marker(Expr),
}

#[derive(Clone, Debug)]
pub enum PatEvent {
    Assign(String, Sequence),
    Value(Item),
}

#[derive(Clone, Debug)]
pub struct PatternOutcome {
    pub events: Vec<PatEvent>,
    pub values: Sequence,
    pub vars: Vec<(String, Sequence)>,
    pub matched: bool,
}

impl PatternOutcome {
    pub fn from_events(events: Vec<PatEvent>) -> PatternOutcome {
        let mut values = Vec::new();
        let mut vars: Vec<(String, Sequence)> = Vec::new();
        for ev in &events {
            match ev {
                PatEvent::Assign(name, seq) => {
                    if let Some((_, existing)) = vars.iter_mut().find(|(n, _)| n == name) {
                        existing.extend(seq.clone());
                    } else {
                        vars.push((name.clone(), seq.clone()));
                    }
                }
                PatEvent::Value(item) => values.push(item.clone()),
            }
        }
        PatternOutcome {
            events,
            values,
            vars,
            matched: true,
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing patterns
// ---------------------------------------------------------------------------

pub fn parse_pattern(src: &str) -> Result<Pattern, String> {
    let mut p = PatternParser {
        s: src,
        pos: 0,
        template_prefixes: vec!["t".into(), "template".into()],
        text_policy: TextPolicy::default(),
        sibling_counter: 0,
        last_sibling_id: None,
    };
    let units = p.parse_nodes(None)?;
    p.skip_ws();
    if p.pos < p.s.len() {
        return Err(format!("unexpected trailing text in pattern at offset {}", p.pos));
    }
    if units.is_empty() {
        return Err("empty pattern".into());
    }
    Ok(Pattern { units })
}

struct PatternParser<'a> {
    s: &'a str,
    pos: usize,
    template_prefixes: Vec<String>,
    text_policy: TextPolicy,
    sibling_counter: usize,
    last_sibling_id: Option<String>,
}

fn template_local_name<'a>(name: &'a str, prefixes: &[String]) -> Option<&'a str> {
    let (prefix, local) = name.split_once(':')?;
    prefixes
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(prefix))
        .then_some(local)
}

fn parse_bool_attr(value: &str) -> bool {
    let normalized = value.trim().to_ascii_lowercase();
    !matches!(normalized.as_str(), "false" | "0" | "no" | "off")
}

impl<'a> PatternParser<'a> {
    fn bytes(&self) -> &[u8] {
        self.s.as_bytes()
    }

    fn eof(&self) -> bool {
        self.pos >= self.s.len()
    }

    fn starts(&self, pat: &str) -> bool {
        self.s[self.pos..].starts_with(pat)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.s[self.pos..].chars().next() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn parse_nodes(&mut self, closing: Option<&str>) -> Result<Vec<PatNode>, String> {
        let mut units: Vec<PatNode> = Vec::new();
        loop {
            if self.eof() {
                if let Some(c) = closing {
                    return Err(format!("pattern is missing closing tag `</{}>`", c));
                }
                break;
            }
            if self.starts("</") {
                let save = self.pos;
                self.pos += 2;
                self.skip_ws();
                let (name, _) = self.read_name()?;
                self.skip_ws();
                if self.bytes().get(self.pos) == Some(&b'>') {
                    self.pos += 1;
                } else {
                    return Err(format!("malformed closing tag `</{}>` in pattern", name));
                }
                if let Some(exp) = closing {
                    if name == exp {
                        return Ok(units);
                    }
                    return Err(format!(
                        "mismatched closing tag `</{}>` in pattern (expected `</{}>`)",
                        name, exp
                    ));
                }
                self.pos = save;
                return Err(format!("unexpected closing tag `</{}>` in pattern", name));
            }
            if self.starts("<!--") {
                if let Some(end) = self.s[self.pos + 4..].find("-->") {
                    self.pos += 4 + end + 3;
                    continue;
                }
                return Err("unterminated comment in pattern".into());
            }
            if self.starts("<!") || self.starts("<?") {
                let end_char = if self.starts("<?") { "?>" } else { ">" };
                if let Some(end) = self.s[self.pos..].find(end_char) {
                    self.pos += end + end_char.len();
                    continue;
                }
                return Err("unterminated declaration in pattern".into());
            }
            if self.bytes().get(self.pos) == Some(&b'<') {
                if let Some(node) = self.parse_element()? {
                    units.push(node);
                }
                continue;
            }
            // Text and inline markers.
            let nodes = self.parse_text_run()?;
            units.extend(nodes);
        }
        Ok(units)
    }

    fn read_name(&mut self) -> Result<(String, usize), String> {
        let start = self.pos;
        while let Some(ch) = self.s[self.pos..].chars().next() {
            let ok = ch.is_alphanumeric() || ch == '_' || ch == ':' || ch == '-' || ch == '.';
            if ok {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        Ok((self.s[start..self.pos].to_string(), self.pos))
    }

    fn parse_element(&mut self) -> Result<Option<PatNode>, String> {
        // Self-closing etc. are parsed here.
        self.pos += 1; // '<'
        let (name, _) = self.read_name()?;
        if name.is_empty() {
            return Err(format!("expected a tag name after `<` at offset {}", self.pos));
        }
        let mut raw_attrs: Vec<(String, String)> = Vec::new();
        let mut self_closing = false;
        loop {
            self.skip_ws();
            if self.starts("/>") {
                self.pos += 2;
                self_closing = true;
                break;
            }
            if self.bytes().get(self.pos) == Some(&b'>') {
                self.pos += 1;
                break;
            }
            if self.eof() {
                return Err(format!("unterminated start tag `<{}>` in pattern", name));
            }
            let (aname, _) = self.read_name()?;
            if aname.is_empty() {
                return Err(format!("invalid attribute in pattern tag `<{}>`", name));
            }
            self.skip_ws();
            if self.bytes().get(self.pos) == Some(&b'=') {
                self.pos += 1;
                self.skip_ws();
                let value = match self.bytes().get(self.pos) {
                    Some(b'"') | Some(b'\'') => {
                        let q = self.bytes()[self.pos] as char;
                        self.pos += 1;
                        let start = self.pos;
                        while self.pos < self.s.len() {
                            let ch = self.s[self.pos..].chars().next().unwrap();
                            if ch == q {
                                break;
                            }
                            self.pos += ch.len_utf8();
                        }
                        let v = self.s[start..self.pos].to_string();
                        if self.bytes().get(self.pos) == Some(&(q as u8)) {
                            self.pos += 1;
                        }
                        v
                    }
                    Some(_) => {
                        let start = self.pos;
                        while let Some(ch) = self.s[self.pos..].chars().next() {
                            if ch.is_whitespace() || ch == '>' || ch == '/' {
                                break;
                            }
                            self.pos += ch.len_utf8();
                        }
                        self.s[start..self.pos].to_string()
                    }
                    None => String::new(),
                };
                raw_attrs.push((aname, value));
            } else {
                raw_attrs.push((aname, String::new()));
            }
        }

        let is_void = matches!(
            name.to_ascii_lowercase().as_str(),
            "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta"
                | "param" | "source" | "track" | "wbr"
        );

        // Register namespace-based template prefixes and keep xmlns
        // declarations out of the normal attribute matching constraints.
        let mut declared_prefixes = Vec::new();
        let mut attr_index = 0;
        while attr_index < raw_attrs.len() {
            if let Some(prefix) = raw_attrs[attr_index].0.strip_prefix("xmlns:") {
                if raw_attrs[attr_index].1.trim()
                    == "http://www.benibela.de/2011/templateparser"
                {
                    declared_prefixes.push(prefix.to_string());
                }
                raw_attrs.remove(attr_index);
            } else {
                attr_index += 1;
            }
        }
        for prefix in declared_prefixes {
            if !self
                .template_prefixes
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&prefix))
            {
                self.template_prefixes.push(prefix);
            }
        }

        // Special Xidel template tags.
        let mut pattern_name = name.clone();
        if let Some(local) = template_local_name(&name, &self.template_prefixes).map(str::to_string)
        {
            if local == "element" {
                // t:element matches any element name but keeps attributes,
                // conditions and children.
                pattern_name = "*".to_string();
            } else {
                if local == "meta" || local == "meta-attribute" {
                    if local == "meta" {
                        for (aname, avalue) in &raw_attrs {
                            match aname.to_ascii_lowercase().as_str() {
                                "text-matching" | "default-text-matching" => {
                                    let value = decode_entities(avalue).trim().to_ascii_lowercase();
                                    self.text_policy.mode = match value.as_str() {
                                        "eq" | "exact" | "equals" => TextPolicyMode::Eq,
                                        "starts-with" | "starts" => TextPolicyMode::StartsWith,
                                        "ends-with" | "ends" => TextPolicyMode::EndsWith,
                                        "contains" => TextPolicyMode::Contains,
                                        _ => TextPolicyMode::Substring,
                                    };
                                }
                                "text-case-sensitive" | "default-case-sensitive" => {
                                    self.text_policy.case_sensitive =
                                        parse_bool_attr(&decode_entities(avalue));
                                }
                                _ => {}
                            }
                        }
                    }
                    if !self_closing && !is_void {
                        let _ = self.parse_nodes(Some(&name))?;
                    }
                    return Ok(None);
                }
                if local == "switch" || local == "switch-prioritized" {
                    let mut prioritized = local == "switch-prioritized";
                    for (aname, avalue) in &raw_attrs {
                        if aname.eq_ignore_ascii_case("prioritized") {
                            prioritized = parse_bool_attr(avalue);
                        }
                    }
                    let children = if self_closing {
                        Vec::new()
                    } else {
                        self.parse_nodes(Some(&name))?
                    };
                    return Ok(Some(PatNode::Switch {
                        children,
                        prioritized,
                    }));
                }
                if local == "if" || local == "else" {
                    let test_raw = raw_attrs
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("test"))
                        .map(|(_, v)| decode_entities(v));
                    let test = match test_raw {
                        Some(raw) => Some(parse_expr_source(&raw)?),
                        None if local == "if" => Some(parse_expr_source("true()")?),
                        None => None,
                    };
                    let children = if self_closing {
                        Vec::new()
                    } else {
                        self.parse_nodes(Some(&name))?
                    };
                    return Ok(Some(if local == "if" {
                        PatNode::If {
                            test: test.unwrap_or_else(|| parse_expr_source("true()").unwrap()),
                            children,
                        }
                    } else {
                        PatNode::Else { test, children }
                    }));
                }
                if local == "s" {
                    if self_closing {
                        return Ok(None);
                    }
                    let raw = self.read_raw_until_close(&name)?;
                    let expr = parse_query(&decode_entities(&raw))?;
                    return Ok(Some(PatNode::Read { expr }));
                }
                if local == "match-text" {
                    let mut spec = TextMatchSpec::default();
                    for (aname, avalue) in &raw_attrs {
                        let key = aname.to_ascii_lowercase();
                        let value = decode_entities(avalue);
                        match key.as_str() {
                            "starts-with" => spec.starts_with = Some(value),
                            "ends-with" => spec.ends_with = Some(value),
                            "contains" => spec.contains = Some(value),
                            "eq" | "is" => spec.eq = Some(value),
                            "matches" | "regex" => spec.matches = Some(value),
                            "list-contains" => spec.list_contains = Some(value),
                            "case-sensitive" => spec.case_sensitive = parse_bool_attr(&value),
                            "condition" => {
                                spec.condition = Some(parse_expr_source(&value)?);
                            }
                            _ => {}
                        }
                    }
                    if !self_closing {
                        let _ = self.parse_nodes(Some(&name))?;
                    }
                    return Ok(Some(PatNode::MatchText(spec)));
                }
                if local == "read" {
                    let var = raw_attrs
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("var"))
                        .map(|(_, v)| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| "_result".into());
                    let source_raw = raw_attrs
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("source"))
                        .map(|(_, v)| decode_entities(v))
                        .ok_or_else(|| "<t:read> is missing its `source` attribute".to_string())?;
                    let source = parse_expr_source(&source_raw)?;
                    if !self_closing {
                        // The command itself has no matchable children.
                        let _ = self.parse_nodes(Some(&name))?;
                    }
                    let expr = Expr::Assign {
                        target: crate::xpath::ast::AssignTarget::Var(var.clone()),
                        value: Box::new(source),
                    };
                    let _ = var;
                    return Ok(Some(PatNode::Read { expr }));
                }
                if local == "loop" {
                    let min = raw_attrs
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("min"))
                        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    let max = raw_attrs
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("max"))
                        .map(|(_, v)| v.trim().parse::<usize>().ok())
                        .unwrap_or(None);
                    let children = if self_closing {
                        Vec::new()
                    } else {
                        self.parse_nodes(Some(&name))?
                    };
                    return Ok(Some(PatNode::Loop { children, min, max }));
                }
                if local == "siblings-header" || local == "siblings" {
                    let explicit_id = raw_attrs
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("id"))
                        .map(|(_, v)| v.clone())
                        .filter(|v| !v.is_empty());
                    let id = if local == "siblings-header" {
                        let id = explicit_id.unwrap_or_else(|| {
                            self.sibling_counter += 1;
                            format!("__siblings_{}", self.sibling_counter)
                        });
                        self.last_sibling_id = Some(id.clone());
                        id
                    } else {
                        explicit_id
                            .or_else(|| self.last_sibling_id.clone())
                            .unwrap_or_else(|| "default".into())
                    };
                    let children = if self_closing {
                        Vec::new()
                    } else {
                        self.parse_nodes(Some(&name))?
                    };
                    return Ok(Some(if local == "siblings-header" {
                        PatNode::SiblingsHeader { id, children }
                    } else {
                        PatNode::SiblingsReplay { id, children }
                    }));
                }
                // Unknown template control tags are optional wrappers.
                let children = if self_closing {
                    Vec::new()
                } else {
                    self.parse_nodes(Some(&name))?
                };
                return Ok(Some(PatNode::Loop {
                    children,
                    min: 0,
                    max: Some(1),
                }));
            }
        }

        let mut optional = false;
        let mut condition = None;
        let mut attrs = Vec::new();
        for (aname, avalue) in &raw_attrs {
            if let Some(local) = template_local_name(aname, &self.template_prefixes) {
                if local == "optional" {
                    optional = parse_bool_attr(avalue);
                } else if local == "condition" {
                    condition = Some(parse_expr_source(avalue)?);
                }
                continue;
            }
            let value = parse_attr_value(avalue)?;
            attrs.push(PatAttr {
                name: aname.clone(),
                value,
            });
        }

        let children = if self_closing || is_void {
            Vec::new()
        } else {
            self.parse_nodes(Some(&name))?
        };
        if is_void && !self_closing {
            // A void tag has no closing tag; parse_nodes was skipped.
        }
        let quant = self.parse_quantifier()?;
        Ok(Some(PatNode::Element(PatElement {
            name: pattern_name,
            attrs,
            children,
            quant,
            optional,
            condition,
        })))
    }

    fn read_raw_until_close(&mut self, name: &str) -> Result<String, String> {
        let close = format!("</{}>", name);
        let Some(offset) = self.s[self.pos..].find(&close) else {
            return Err(format!("unclosed `<{}>` in pattern", name));
        };
        let content = self.s[self.pos..self.pos + offset].to_string();
        self.pos += offset + close.len();
        Ok(content)
    }

    fn parse_quantifier(&mut self) -> Result<Quant, String> {
        let save = self.pos;
        self.skip_ws();
        if self.bytes().get(self.pos) == Some(&b'+') {
            self.pos += 1;
            return Ok(Quant::OneOrMore);
        }
        if self.bytes().get(self.pos) == Some(&b'*') {
            self.pos += 1;
            return Ok(Quant::ZeroOrMore);
        }
        if self.bytes().get(self.pos) == Some(&b'?') {
            self.pos += 1;
            return Ok(Quant::Optional);
        }
        if self.bytes().get(self.pos) == Some(&b'{') {
            if let Ok(end) = find_matching_brace(self.s, self.pos) {
                let inner = self.s[self.pos + 1..end].trim();
                if !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit() || c == ',' || c == ' ') {
                    if let Some((a, b)) = inner.split_once(',') {
                        let min = a.trim().parse::<usize>().unwrap_or(0);
                        let max = if b.trim().is_empty() {
                            None
                        } else {
                            Some(b.trim().parse::<usize>().map_err(|_| format!("invalid repetition quantifier `{{{}}}`", inner))?)
                        };
                        self.pos = end + 1;
                        return Ok(Quant::Range(min, max));
                    } else if let Ok(n) = inner.parse::<usize>() {
                        self.pos = end + 1;
                        return Ok(Quant::Exact(n));
                    }
                }
            }
        }
        self.pos = save;
        Ok(Quant::One)
    }

    fn parse_marker_at(&mut self) -> Result<Expr, String> {
        let end = find_matching_brace(self.s, self.pos)?;
        let content = &self.s[self.pos + 1..end];
        self.pos = end + 1;
        make_marker_expr(content)
    }

    /// Parse a contiguous run of text and inline markers (up to the next tag).
    fn parse_text_run(&mut self) -> Result<Vec<PatNode>, String> {
        let mut parts: Vec<PatTextPart> = Vec::new();
        let mut any_nonws = false;
        while !self.eof() && self.bytes().get(self.pos) != Some(&b'<') {
            let ch = self.s[self.pos..].chars().next().unwrap();
            if ch == '{' {
                if self.bytes().get(self.pos + 1) == Some(&b'{') {
                    parts.push(PatTextPart::Static("{".into()));
                    any_nonws = true;
                    self.pos += 2;
                    continue;
                }
                let expr = self.parse_marker_at()?;
                parts.push(PatTextPart::Marker(expr));
            } else if ch == '}' {
                if self.bytes().get(self.pos + 1) == Some(&b'}') {
                    parts.push(PatTextPart::Static("}".into()));
                    any_nonws = true;
                    self.pos += 2;
                } else {
                    parts.push(PatTextPart::Static("}".into()));
                    any_nonws = true;
                    self.pos += 1;
                }
            } else {
                let start = self.pos;
                while self.pos < self.s.len() {
                    let c = self.s[self.pos..].chars().next().unwrap();
                    if c == '<' || c == '{' || c == '}' {
                        break;
                    }
                    self.pos += c.len_utf8();
                }
                let text = &self.s[start..self.pos];
                if text.chars().any(|c| !c.is_whitespace()) {
                    any_nonws = true;
                }
                parts.push(PatTextPart::Static(decode_entities(text)));
            }
        }
        if any_nonws {
            let mut cleaned: Vec<PatTextPart> = Vec::new();
            for part in parts {
                match part {
                    PatTextPart::Static(s) => {
                        let collapsed = collapse_ws(&s);
                        if !collapsed.is_empty() {
                            cleaned.push(PatTextPart::Static(collapsed));
                        }
                    }
                    other => cleaned.push(other),
                }
            }
            if cleaned.is_empty() {
                Ok(Vec::new())
            } else {
                Ok(vec![PatNode::Text {
                    parts: cleaned,
                    policy: self.text_policy.clone(),
                }])
            }
        } else {
            // Only whitespace and standalone markers: markers become zero-width
            // units, whitespace is ignored.
            let markers = parts
                .into_iter()
                .filter_map(|p| match p {
                    PatTextPart::Marker(e) => Some(PatNode::Marker { expr: e }),
                    _ => None,
                })
                .collect();
            Ok(markers)
        }
    }
}

fn decode_entities(s: &str) -> String {
    let mut out = String::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi) = s[i..].find(';') {
                let name = &s[i + 1..i + semi];
                if !name.is_empty() && name.len() < 40 && !name.contains(char::is_whitespace) {
                    if let Some(c) = resolve_entity(name) {
                        out.push(c);
                        i += semi + 1;
                        continue;
                    }
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_attr_value(raw: &str) -> Result<PatAttrValue, String> {
    let mut parts: Vec<PatTextPart> = Vec::new();
    let mut cur = String::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = raw[i..].chars().next().unwrap();
        if ch == '{' {
            if bytes.get(i + 1) == Some(&b'{') {
                cur.push('{');
                i += 2;
                continue;
            }
            if !cur.is_empty() {
                parts.push(PatTextPart::Static(decode_entities(&cur)));
                cur.clear();
            }
            let end = find_matching_brace(raw, i)?;
            let expr = make_marker_expr(&raw[i + 1..end])?;
            parts.push(PatTextPart::Marker(expr));
            i = end + 1;
        } else if ch == '}' {
            if bytes.get(i + 1) == Some(&b'}') {
                cur.push('}');
                i += 2;
            } else {
                cur.push('}');
                i += 1;
            }
        } else {
            cur.push(ch);
            i += ch.len_utf8();
        }
    }
    if parts.is_empty() {
        Ok(PatAttrValue::Static(decode_entities(&cur)))
    } else {
        if !cur.is_empty() {
            parts.push(PatTextPart::Static(decode_entities(&cur)));
        }
        Ok(PatAttrValue::Mixed(parts))
    }
}

fn is_qname(s: &str) -> bool {
    let parts = s.split(':');
    let count = parts.clone().count();
    if count > 2 {
        return false;
    }
    for (i, p) in parts.enumerate() {
        if p.is_empty() {
            return false;
        }
        let mut chars = p.chars();
        let first = match chars.next() {
            Some(c) => c,
            None => return false,
        };
        if !(first == '_' || first.is_alphabetic()) {
            return false;
        }
        if !chars.all(|c| c == '_' || c == '-' || c.is_alphanumeric()) {
            return false;
        }
        if i == 0 && count == 2 && false {
            return false;
        }
    }
    true
}

fn expression_has_attribute_axis(expr: &Expr) -> bool {
    match expr {
        Expr::Path { base, steps } => {
            matches!(base, PathBase::Expr(inner) if expression_has_attribute_axis(inner))
                || steps.iter().any(|step| {
                    step.axis == Axis::Attribute
                        || step.predicates.iter().any(expression_has_attribute_axis)
                        || step
                            .expr
                            .as_deref()
                            .map(expression_has_attribute_axis)
                            .unwrap_or(false)
                })
        }
        Expr::Assign { value, .. } => expression_has_attribute_axis(value),
        Expr::Unary { expr, .. } => expression_has_attribute_axis(expr),
        Expr::Binary { lhs, rhs, .. }
        | Expr::Range { lhs, rhs }
        | Expr::SimpleMap { lhs, rhs } => {
            expression_has_attribute_axis(lhs) || expression_has_attribute_axis(rhs)
        }
        Expr::Sequence(items) | Expr::Array(items) => {
            items.iter().any(expression_has_attribute_axis)
        }
        Expr::FunctionCall { args, .. } => args.iter().any(expression_has_attribute_axis),
        Expr::Filter { base, predicates } => {
            expression_has_attribute_axis(base)
                || predicates.iter().any(expression_has_attribute_axis)
        }
        Expr::If {
            cond,
            then_expr,
            else_expr,
        } => {
            expression_has_attribute_axis(cond)
                || expression_has_attribute_axis(then_expr)
                || expression_has_attribute_axis(else_expr)
        }
        Expr::Prolog { body, .. } => expression_has_attribute_axis(body),
        Expr::StringCtor(parts) => parts.iter().any(|part| match part {
            crate::xpath::ast::CtorPart::Expr(inner) => expression_has_attribute_axis(inner),
            crate::xpath::ast::CtorPart::Text(_) => false,
        }),
        _ => false,
    }
}

/// Turn marker contents into an expression.  `{$name}` is Xidel shorthand for
/// `name := .`; everything else is an ordinary expression.
pub fn make_marker_expr(content: &str) -> Result<Expr, String> {
    // The template parser decodes XML entity references once before the
    // enclosed expression is parsed.
    let decoded = decode_entities(content);
    let t = decoded.trim();
    if let Some(rest) = t.strip_prefix('$') {
        if is_qname(rest.trim()) {
            return Ok(Expr::Assign {
                target: crate::xpath::ast::AssignTarget::Var(rest.trim().to_string()),
                value: Box::new(Expr::ContextItem),
            });
        }
    }
    parse_expr_source(t)
}

// ---------------------------------------------------------------------------
// Matching
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct MarkerPlan {
    expr: Expr,
    context: NodeRef,
    /// Older patterns use element-relative expressions such as `@href` inside
    /// an attribute marker.  Attribute markers first evaluate with the
    /// attribute node as context (so `.` reads the attribute value) and fall
    /// back to the element context when that produces nothing.
    fallback: Option<NodeRef>,
    matched_text: Option<String>,
    span_start: Option<usize>,
}

fn is_matched_text_expr(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::FunctionCall { name, args }
            if args.is_empty() && name.rsplit(':').next() == Some("matched-text")
    )
}

fn quant_bounds(q: &Quant, optional: bool) -> (usize, Option<usize>) {
    if optional {
        return (0, Some(1));
    }
    match q {
        Quant::One => (1, Some(1)),
        Quant::Optional => (0, Some(1)),
        Quant::ZeroOrMore => (0, None),
        Quant::OneOrMore => (1, None),
        Quant::Range(a, b) => (*a, *b),
        Quant::Exact(n) => (*n, Some(*n)),
    }
}

fn candidates_for(enclosing: &NodeRef, include_self: bool) -> Vec<NodeRef> {
    let mut out = Vec::new();
    if include_self && enclosing.is_element() {
        out.push(enclosing.clone());
    }
    for n in enclosing.descendants() {
        if n.is_element() || n.is_text() {
            out.push(n);
        }
    }
    out
}

fn is_descendant_or_self(cand: &NodeRef, ancestor: &NodeRef) -> bool {
    if cand == ancestor {
        return true;
    }
    let mut cur = cand.parent();
    while let Some(p) = cur {
        if &p == ancestor {
            return true;
        }
        cur = p.parent();
    }
    false
}

fn skip_subtree(cands: &[NodeRef], idx: usize, matched: &NodeRef) -> usize {
    let mut j = idx + 1;
    while j < cands.len() && is_descendant_or_self(&cands[j], matched) {
        j += 1;
    }
    j
}

fn pat_name_matches(name: &str, pat: &str) -> bool {
    if pat == "*" {
        return true;
    }
    let a = name.rsplit(':').next().unwrap_or(name);
    let b = pat.rsplit(':').next().unwrap_or(pat);
    a == b
}

fn text_match_spec(
    runtime: &mut Runtime,
    spec: &TextMatchSpec,
    node: &NodeRef,
    ctx: &EvalCtx,
) -> Result<bool, XError> {
    let actual = node.string_value();
    let case_equal = |left: &str, right: &str| {
        if spec.case_sensitive {
            left == right
        } else {
            left.to_lowercase() == right.to_lowercase()
        }
    };
    let case_prefix = |value: &str, prefix: &str| {
        if spec.case_sensitive {
            value.starts_with(prefix)
        } else {
            value.to_lowercase().starts_with(&prefix.to_lowercase())
        }
    };
    let case_suffix = |value: &str, suffix: &str| {
        if spec.case_sensitive {
            value.ends_with(suffix)
        } else {
            value.to_lowercase().ends_with(&suffix.to_lowercase())
        }
    };
    let case_contains = |value: &str, needle: &str| {
        if spec.case_sensitive {
            value.contains(needle)
        } else {
            value.to_lowercase().contains(&needle.to_lowercase())
        }
    };
    if let Some(expected) = &spec.starts_with {
        if !case_prefix(&actual, expected) {
            return Ok(false);
        }
    }
    if let Some(expected) = &spec.ends_with {
        if !case_suffix(&actual, expected) {
            return Ok(false);
        }
    }
    if let Some(expected) = &spec.contains {
        if !case_contains(&actual, expected) {
            return Ok(false);
        }
    }
    if let Some(expected) = &spec.eq {
        if !case_equal(&actual, expected) {
            return Ok(false);
        }
    }
    if let Some(pattern) = &spec.matches {
        let mut builder = regex::RegexBuilder::new(pattern);
        builder.case_insensitive(!spec.case_sensitive);
        let regex = builder
            .build()
            .map_err(|e| XError::new("FORX0002", e.to_string()))?;
        if !regex.is_match(&actual) {
            return Ok(false);
        }
    }
    if let Some(expected) = &spec.list_contains {
        let found = actual.split(',').any(|part| {
            let part = part.trim();
            if spec.case_sensitive {
                part == expected
            } else {
                part.eq_ignore_ascii_case(expected)
            }
        });
        if !found {
            return Ok(false);
        }
    }
    if let Some(condition) = &spec.condition {
        if !eval_condition(runtime, condition, node, ctx)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn eval_condition(runtime: &mut Runtime, expr: &Expr, node: &NodeRef, ctx: &EvalCtx) -> Result<bool, XError> {
    let base = runtime.assignment_log.len();
    let c = ctx.with_item(Item::Node(node.clone()));
    let res = runtime.eval_expr(expr, &c);
    // Conditions must not produce output variables.
    runtime.assignment_log.truncate(base);
    runtime.effective_boolean(&res?)
}

fn match_element(
    runtime: &mut Runtime,
    pe: &PatElement,
    node: &NodeRef,
    ctx: &EvalCtx,
) -> Result<Option<Vec<MarkerPlan>>, XError> {
    if !node.is_element() {
        return Ok(None);
    }
    if !pat_name_matches(&node.local_name(), &pe.name) {
        return Ok(None);
    }
    let ci = node.format() == crate::dom::InputFormat::Html;
    for attr in &pe.attrs {
        let actual = if ci {
            node.attr_ci(&attr.name)
        } else {
            node.attr(&attr.name)
        };
        let Some(actual) = actual else {
            return Ok(None);
        };
        match &attr.value {
            PatAttrValue::Static(expected) => {
                if expected.is_empty() {
                    // Presence-only boolean attribute.
                    continue;
                }
                let eq = if attr.name.eq_ignore_ascii_case("class") {
                    let wanted: Vec<&str> = expected.split_whitespace().collect();
                    let actual_tokens: Vec<&str> = actual.split_whitespace().collect();
                    !wanted.is_empty()
                        && wanted.iter().all(|token| {
                            actual_tokens
                                .iter()
                                .any(|actual| actual.eq_ignore_ascii_case(token))
                        })
                } else if ci && attr.name.eq_ignore_ascii_case("type") {
                    actual.eq_ignore_ascii_case(expected)
                } else {
                    actual == expected
                };
                if !eq {
                    return Ok(None);
                }
            }
            PatAttrValue::Mixed(parts) => {
                // Ensure every static fragment appears in order. This is used
                // for patterns like href="/watch?v={id:=...}".
                let mut rest = actual;
                for p in parts {
                    if let PatTextPart::Static(s) = p {
                        if s.is_empty() {
                            continue;
                        }
                        if let Some(pos) = rest.find(s.as_str()) {
                            rest = &rest[pos + s.len()..];
                        } else {
                            return Ok(None);
                        }
                    }
                }
            }
        }
    }
    if let Some(cond) = &pe.condition {
        if !eval_condition(runtime, cond, node, ctx)? {
            return Ok(None);
        }
    }
    let mut plans = Vec::new();
    // Attribute markers are evaluated before children.  They use the attribute
    // node as their primary context, with the element as a compatibility
    // fallback for older `{name := @attr}` patterns.
    for attr in &pe.attrs {
        if let PatAttrValue::Mixed(parts) = &attr.value {
            let attr_node = node.attr_node(&attr.name);
            for p in parts {
                if let PatTextPart::Marker(e) = p {
                    plans.push(match attr_node.clone() {
                        Some(attribute) => MarkerPlan {
                            expr: e.clone(),
                            context: attribute,
                            fallback: expression_has_attribute_axis(e).then(|| node.clone()),
                            matched_text: None,
                            span_start: None,
                        },
                        None => MarkerPlan {
                            expr: e.clone(),
                            context: node.clone(),
                            fallback: None,
                            matched_text: None,
                            span_start: None,
                        },
                    });
                }
            }
        }
    }
    let cands = candidates_for(node, false);
    if let Some((_pos, child_plans)) = match_units(runtime, &pe.children, node, &cands, 0, ctx)? {
        plans.extend(child_plans);
    } else {
        return Ok(None);
    }
    Ok(Some(plans))
}

fn text_parts_match(parts: &[PatTextPart], text: &str) -> bool {
    let hay = collapse_ws(text);
    let mut rest = hay.as_str();
    for p in parts {
        if let PatTextPart::Static(s) = p {
            if s.is_empty() {
                continue;
            }
            if let Some(pos) = rest.find(s.as_str()) {
                rest = &rest[pos + s.len()..];
            } else {
                // Fallbacks for patterns that span multiple text nodes or have
                // case differences in HTML.
                if let Some(pos) = hay.to_lowercase().find(&s.to_lowercase()) {
                    let _ = pos;
                    // Re-run with lowercased matching.
                    return text_parts_match_ci(parts, &hay);
                }
                return false;
            }
        }
    }
    true
}

fn text_parts_match_ci(parts: &[PatTextPart], hay_lower: &str) -> bool {
    let mut rest = hay_lower;
    for p in parts {
        if let PatTextPart::Static(s) = p {
            if s.is_empty() {
                continue;
            }
            if let Some(pos) = rest.find(&s.to_lowercase()) {
                rest = &rest[pos + s.len()..];
            } else {
                return false;
            }
        }
    }
    true
}

fn text_parts_match_policy(parts: &[PatTextPart], text: &str, policy: &TextPolicy) -> bool {
    if policy.mode == TextPolicyMode::Substring {
        return text_parts_match(parts, text);
    }
    let hay = collapse_ws(text);
    let pattern = collapse_ws(
        &parts
            .iter()
            .filter_map(|part| match part {
                PatTextPart::Static(value) => Some(value.as_str()),
                PatTextPart::Marker(_) => None,
            })
            .collect::<String>(),
    );
    let (hay, pattern) = if policy.case_sensitive {
        (hay, pattern)
    } else {
        (hay.to_lowercase(), pattern.to_lowercase())
    };
    match policy.mode {
        TextPolicyMode::Substring => unreachable!(),
        TextPolicyMode::Eq => hay == pattern,
        TextPolicyMode::StartsWith => hay.starts_with(&pattern),
        TextPolicyMode::EndsWith => hay.ends_with(&pattern),
        TextPolicyMode::Contains => hay.contains(&pattern),
    }
}

fn switch_branch_units<'a>(
    runtime: &mut Runtime,
    branch: &'a PatNode,
    enclosing: &NodeRef,
    ctx: &EvalCtx,
) -> Result<Option<&'a [PatNode]>, XError> {
    match branch {
        PatNode::If { test, children } => {
            if eval_condition(runtime, test, enclosing, ctx)? {
                Ok(Some(children))
            } else {
                Ok(None)
            }
        }
        PatNode::Else { test, children } => {
            let take = match test {
                Some(test) => eval_condition(runtime, test, enclosing, ctx)?,
                None => true,
            };
            Ok(take.then_some(children))
        }
        _ => Ok(Some(std::slice::from_ref(branch))),
    }
}

fn match_switch(
    runtime: &mut Runtime,
    children: &[PatNode],
    prioritized: bool,
    enclosing: &NodeRef,
    cands: &[NodeRef],
    pos: usize,
    ctx: &EvalCtx,
) -> Result<Option<(usize, Vec<MarkerPlan>)>, XError> {
    if prioritized {
        // Pick the first pattern alternative that has any match.
        for branch in children {
            let Some(units) = switch_branch_units(runtime, branch, enclosing, ctx)? else {
                continue;
            };
            if let Some(found) = match_units(runtime, units, enclosing, cands, pos, ctx)? {
                return Ok(Some(found));
            }
        }
    } else {
        // Pick whichever alternative occurs earliest in the input.
        for idx in pos..cands.len() {
            let one_candidate = &cands[idx..idx + 1];
            for branch in children {
                let Some(units) = switch_branch_units(runtime, branch, enclosing, ctx)? else {
                    continue;
                };
                if let Some((_relative, branch_plans)) =
                    match_units(runtime, units, enclosing, one_candidate, 0, ctx)?
                {
                    let next = skip_subtree(cands, idx, &cands[idx]);
                    return Ok(Some((next, branch_plans)));
                }
            }
        }
    }
    Ok(None)
}

fn direct_element_children(node: &NodeRef) -> Vec<NodeRef> {
    node.children()
        .into_iter()
        .filter(|child| child.is_element())
        .collect()
}

fn match_siblings_header(
    runtime: &mut Runtime,
    id: &str,
    children: &[PatNode],
    enclosing: &NodeRef,
    cands: &[NodeRef],
    ctx: &EvalCtx,
) -> Result<Option<(usize, Vec<MarkerPlan>)>, XError> {
    let siblings = direct_element_children(enclosing);
    let mut used = std::collections::HashSet::new();
    let mut order = Vec::new();
    let mut plans = Vec::new();
    for child in children {
        let PatNode::Element(element) = child else {
            return Ok(None);
        };
        let mut found = None;
        for (idx, candidate) in siblings.iter().enumerate() {
            if used.contains(&idx) {
                continue;
            }
            if let Some(child_plans) = match_element(runtime, element, candidate, ctx)? {
                found = Some((idx, child_plans));
                break;
            }
        }
        let Some((idx, child_plans)) = found else {
            return Ok(None);
        };
        used.insert(idx);
        order.push(idx);
        plans.extend(child_plans);
    }
    runtime.pattern_sibling_orders.insert(id.to_string(), order);
    Ok(Some((cands.len(), plans)))
}

fn match_siblings_replay(
    runtime: &mut Runtime,
    id: &str,
    children: &[PatNode],
    enclosing: &NodeRef,
    cands: &[NodeRef],
    ctx: &EvalCtx,
) -> Result<Option<(usize, Vec<MarkerPlan>)>, XError> {
    let siblings = direct_element_children(enclosing);
    let ordered: Vec<(usize, NodeRef)> = match runtime.pattern_sibling_orders.get(id).cloned() {
        Some(order) => order
            .into_iter()
            .filter_map(|idx| siblings.get(idx).cloned().map(|node| (idx, node)))
            .collect(),
        None => siblings
            .into_iter()
            .enumerate()
            .collect(),
    };
    if children
        .iter()
        .all(|child| matches!(child, PatNode::Element(_)))
    {
        let mut used = std::collections::HashSet::new();
        let mut matched: Vec<(usize, Vec<MarkerPlan>)> = Vec::new();
        for child in children {
            let PatNode::Element(element) = child else {
                unreachable!();
            };
            let mut found = None;
            for (ordered_idx, (original_idx, candidate)) in ordered.iter().enumerate() {
                if used.contains(&ordered_idx) {
                    continue;
                }
                if let Some(child_plans) = match_element(runtime, element, candidate, ctx)? {
                    found = Some((ordered_idx, *original_idx, child_plans));
                    break;
                }
            }
            let Some((ordered_idx, original_idx, child_plans)) = found else {
                return Ok(None);
            };
            used.insert(ordered_idx);
            matched.push((original_idx, child_plans));
        }
        // Xidel exposes replayed variables in original document (column)
        // order, not in the order in which the replay pattern named them.
        matched.sort_by_key(|(original_idx, _)| *original_idx);
        let mut plans = Vec::new();
        for (_, child_plans) in matched {
            plans.extend(child_plans);
        }
        return Ok(Some((cands.len(), plans)));
    }
    let ordered: Vec<NodeRef> = ordered.into_iter().map(|(_, node)| node).collect();
    let Some((_pos, plans)) = match_units(runtime, children, enclosing, &ordered, 0, ctx)? else {
        return Ok(None);
    };
    Ok(Some((cands.len(), plans)))
}

/// Greedy sequence matcher.  Returns the next candidate position and all
/// marker plans in template order.
fn match_units(
    runtime: &mut Runtime,
    units: &[PatNode],
    enclosing: &NodeRef,
    cands: &[NodeRef],
    mut pos: usize,
    ctx: &EvalCtx,
) -> Result<Option<(usize, Vec<MarkerPlan>)>, XError> {
    let mut plans: Vec<MarkerPlan> = Vec::new();
    let mut previous_if_taken: Option<bool> = None;
    for unit in units {
        if !matches!(unit, PatNode::If { .. } | PatNode::Else { .. }) {
            previous_if_taken = None;
        }
        match unit {
            PatNode::Marker { expr } => {
                let matched = is_matched_text_expr(expr);
                plans.push(MarkerPlan {
                    expr: expr.clone(),
                    context: enclosing.clone(),
                    fallback: None,
                    matched_text: matched.then(String::new),
                    span_start: matched.then_some(pos),
                });
            }
            PatNode::Read { expr } => {
                plans.push(MarkerPlan {
                    expr: expr.clone(),
                    context: enclosing.clone(),
                    fallback: None,
                    matched_text: None,
                    span_start: None,
                });
            }
            PatNode::MatchText(spec) => {
                if !text_match_spec(runtime, spec, enclosing, ctx)? {
                    return Ok(None);
                }
            }
            PatNode::Text { parts, policy } => {
                let mut found = None;
                for (idx, cand) in cands.iter().enumerate().skip(pos) {
                    if cand.is_text()
                        && text_parts_match_policy(parts, &cand.node().value, policy)
                    {
                        found = Some(idx);
                        break;
                    }
                }
                let Some(idx) = found else {
                    return Ok(None);
                };
                for p in parts {
                    if let PatTextPart::Marker(e) = p {
                        plans.push(MarkerPlan {
                            expr: e.clone(),
                            context: enclosing.clone(),
                            fallback: None,
                            matched_text: is_matched_text_expr(e).then(String::new),
                            span_start: is_matched_text_expr(e).then_some(pos),
                        });
                    }
                }
                pos = idx + 1;
            }
            PatNode::If { test, children } => {
                let taken = eval_condition(runtime, test, enclosing, ctx)?;
                previous_if_taken = Some(taken);
                if taken {
                    match match_units(runtime, children, enclosing, cands, pos, ctx)? {
                        Some((new_pos, child_plans)) => {
                            plans.extend(child_plans);
                            pos = new_pos;
                        }
                        None => return Ok(None),
                    }
                }
            }
            PatNode::Else { test, children } => {
                if previous_if_taken == Some(true) {
                    continue;
                }
                if previous_if_taken != Some(false) {
                    continue;
                }
                let take = match test {
                    Some(test) => eval_condition(runtime, test, enclosing, ctx)?,
                    None => true,
                };
                if take {
                    match match_units(runtime, children, enclosing, cands, pos, ctx)? {
                        Some((new_pos, child_plans)) => {
                            plans.extend(child_plans);
                            pos = new_pos;
                            previous_if_taken = Some(true);
                        }
                        None => return Ok(None),
                    }
                }
            }
            PatNode::Switch {
                children,
                prioritized,
            } => match match_switch(
                runtime,
                children,
                *prioritized,
                enclosing,
                cands,
                pos,
                ctx,
            )? {
                Some((new_pos, child_plans)) => {
                    plans.extend(child_plans);
                    pos = new_pos;
                }
                None => return Ok(None),
            },
            PatNode::SiblingsHeader { id, children } => {
                match match_siblings_header(runtime, id, children, enclosing, cands, ctx)? {
                    Some((new_pos, child_plans)) => {
                        plans.extend(child_plans);
                        pos = new_pos;
                    }
                    None => return Ok(None),
                }
            }
            PatNode::SiblingsReplay { id, children } => {
                match match_siblings_replay(runtime, id, children, enclosing, cands, ctx)? {
                    Some((new_pos, child_plans)) => {
                        plans.extend(child_plans);
                        pos = new_pos;
                    }
                    None => return Ok(None),
                }
            }
            PatNode::Loop { children, min, max } => {
                let mut count = 0usize;
                let mut last_pos = pos;
                let mut zero_width = 0usize;
                loop {
                    if let Some(m) = max {
                        if count >= *m {
                            break;
                        }
                    }
                    match match_units(runtime, children, enclosing, cands, pos, ctx)? {
                        Some((new_pos, child_plans)) => {
                            if new_pos == pos && child_plans.is_empty() {
                                break;
                            }
                            if new_pos == pos {
                                zero_width += 1;
                            }
                            plans.extend(child_plans);
                            last_pos = new_pos;
                            count += 1;
                            if zero_width > 1000 {
                                break;
                            }
                            pos = new_pos;
                        }
                        None => break,
                    }
                }
                let _ = last_pos;
                if count < *min {
                    return Ok(None);
                }
            }
            PatNode::Element(pe) => {
                let (min, max) = quant_bounds(&pe.quant, pe.optional);
                let mut count = 0usize;
                while max.map(|m| count < m).unwrap_or(true) {
                    let mut found: Option<(usize, usize, Vec<MarkerPlan>)> = None;
                    for (idx, cand) in cands.iter().enumerate().skip(pos) {
                        if cand.is_element() {
                            if let Some(child_plans) = match_element(runtime, pe, cand, ctx)? {
                                let next = skip_subtree(cands, idx, cand);
                                found = Some((next, idx, child_plans));
                                break;
                            }
                        }
                    }
                    match found {
                        Some((next_pos, _idx, child_plans)) => {
                            plans.extend(child_plans);
                            pos = next_pos;
                            count += 1;
                        }
                        None => break,
                    }
                }
                if count < min {
                    return Ok(None);
                }
            }
        }
    }
    for plan in &mut plans {
        if let Some(start) = plan.span_start.take() {
            let end = pos.min(cands.len());
            let mut text = if end > start {
                cands[start..end]
                    .iter()
                    .filter(|candidate| candidate.is_text())
                    .map(|candidate| candidate.node().value.as_str())
                    .collect::<String>()
            } else {
                enclosing.string_value()
            };
            if let Some(line_end) = text.find(['\r', '\n']) {
                text.truncate(line_end);
            }
            plan.matched_text = Some(text);
        }
    }
    Ok(Some((pos, plans)))
}

fn evaluate_marker_plans(
    runtime: &mut Runtime,
    plans: &[MarkerPlan],
    ctx: &EvalCtx,
) -> Result<Vec<PatEvent>, XError> {
    let base_len = runtime.assignment_log.len();
    let mut events = Vec::new();
    for plan in plans {
        let c = ctx.with_item(Item::Node(plan.context.clone()));
        let mut result = if let Some(text) = &plan.matched_text {
            Ok(vec![Item::String(text.clone())])
        } else {
            runtime.eval_expr(&plan.expr, &c)
        };
        let mut logged = runtime.assignment_log.split_off(base_len);
        if let Some(fallback) = &plan.fallback {
            let primary_has_result = result
                .as_ref()
                .map(|sequence| !sequence.is_empty())
                .unwrap_or(false)
                || logged.iter().any(|(_, value)| !value.is_empty());
            if !primary_has_result {
                runtime.assignment_log.truncate(base_len);
                logged.clear();
                let fallback_ctx = ctx.with_item(Item::Node(fallback.clone()));
                result = runtime.eval_expr(&plan.expr, &fallback_ctx);
                logged = runtime.assignment_log.split_off(base_len);
            }
        }
        let seq = match result {
            Ok(s) => s,
            Err(e) => {
                runtime.assignment_log.truncate(base_len);
                return Err(e);
            }
        };
        if !logged.is_empty() {
            for (name, value) in logged {
                events.push(PatEvent::Assign(name, value));
            }
        } else {
            for it in seq {
                events.push(PatEvent::Value(it));
            }
        }
    }
    Ok(events)
}

pub fn run_pattern(
    runtime: &mut Runtime,
    pattern: &Pattern,
    node: &NodeRef,
    ctx: &EvalCtx,
) -> Result<PatternOutcome, XError> {
    runtime.pattern_sibling_orders.clear();
    let include_self = node.is_element();
    let cands = candidates_for(node, include_self);
    let outcome = match match_units(runtime, &pattern.units, node, &cands, 0, ctx)? {
        Some((_pos, plans)) => {
            let events = evaluate_marker_plans(runtime, &plans, ctx)?;
            PatternOutcome::from_events(events)
        }
        None => {
            let mut outcome = PatternOutcome::from_events(Vec::new());
            outcome.matched = false;
            outcome
        }
    };
    Ok(outcome)
}

/// Implementation of the `match(template, node)` built-in.
pub fn match_builtin(runtime: &mut Runtime, args: &[Sequence], ctx: &EvalCtx) -> Result<Sequence, XError> {
    let Some(template) = args.first() else {
        return Err(XError::new("XPTY0004", "match() requires a template argument"));
    };
    let Some(template_item) = template.first() else {
        return Ok(Vec::new());
    };
    let pattern_src = match template_item {
        Item::String(s) => s.clone(),
        Item::Node(n) => {
            // A constructed template node: serialise it. Enclosed expressions
            // have already been evaluated by the caller.
            if n.is_element() {
                n.outer_xml()
            } else {
                n.string_value()
            }
        }
        _ => return Err(XError::new("XPTY0004", "match() template must be a string or node")),
    };
    let pattern = parse_pattern(&pattern_src).map_err(|e| XError::new("XPST0003", format!("invalid pattern: {}", e)))?;
    let node = if let Some(Item::Node(n)) = args.get(1).and_then(|s| s.first()) {
        n.clone()
    } else if let Some(Item::Node(n)) = ctx.context_item() {
        n.clone()
    } else {
        return Err(XError::new("XPTY0004", "match() requires a node"));
    };
    let outcome = run_pattern(runtime, &pattern, &node, ctx)?;
    let mut named: Vec<(String, Sequence)> = Vec::new();
    for ev in &outcome.events {
        if let PatEvent::Assign(name, seq) = ev {
            if let Some((_, existing)) = named.iter_mut().find(|(n, _)| n == name) {
                existing.extend(seq.clone());
            } else {
                named.push((name.clone(), seq.clone()));
            }
        }
    }
    if !named.is_empty() {
        Ok(vec![Item::Object(named)])
    } else {
        Ok(outcome.values)
    }
}
