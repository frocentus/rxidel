//! CSS selector parsing and matching for HTML/XML DOM nodes.

use crate::dom::{InputFormat, NodeRef};

#[derive(Clone, Debug)]
pub struct SelectorList {
    pub selectors: Vec<ComplexSelector>,
}

#[derive(Clone, Debug)]
pub struct ComplexSelector {
    /// Compounds and the combinator connecting each compound to the previous one.
    pub parts: Vec<(Combinator, CompoundSelector)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    Descendant,
    Child,
    AdjacentSibling,
    GeneralSibling,
}

#[derive(Clone, Debug)]
pub struct CompoundSelector {
    pub tag: Option<String>,
    pub universal: bool,
    pub tests: Vec<SimpleSelector>,
}

#[derive(Clone, Debug)]
pub enum SimpleSelector {
    Id(String),
    Class(String),
    Attr {
        name: String,
        op: Option<AttrOp>,
        value: Option<String>,
        case_insensitive: bool,
    },
    Pseudo(PseudoClass),
    Never,
}

#[derive(Clone, Copy, Debug)]
pub enum AttrOp {
    Equals,
    Includes,
    DashMatch,
    Prefix,
    Suffix,
    Substring,
}

#[derive(Clone, Debug)]
pub enum PseudoClass {
    FirstChild,
    LastChild,
    OnlyChild,
    NthChild(i64, i64),
    NthLastChild(i64, i64),
    FirstOfType,
    LastOfType,
    OnlyOfType,
    NthOfType(i64, i64),
    NthLastOfType(i64, i64),
    Empty,
    Root,
    Not(SelectorList),
    Is(SelectorList),
    Has(SelectorList),
    Contains(String),
    Lang(String),
    Checked,
    Disabled,
    Enabled,
    Link,
    Scope,
    Unknown(String),
}

pub fn parse_css(src: &str) -> Result<SelectorList, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut p = CssParser {
        chars: &chars,
        pos: 0,
    };
    let list = p.parse_list(false)?;
    p.skip_ws();
    if p.pos < p.chars.len() {
        return Err(format!("unexpected `{}` in CSS selector", p.peek_char().unwrap_or('?')));
    }
    Ok(list)
}

struct CssParser<'a> {
    chars: &'a [char],
    pos: usize,
}

impl<'a> CssParser<'a> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, off: usize) -> Option<char> {
        self.chars.get(self.pos + off).copied()
    }

    fn peek_char(&self) -> Option<char> {
        self.peek()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.pos += 1;
            } else if c == '/' && self.peek_at(1) == Some('*') {
                self.pos += 2;
                while self.pos < self.chars.len() {
                    if self.peek() == Some('*') && self.peek_at(1) == Some('/') {
                        self.pos += 2;
                        break;
                    }
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn parse_ident(&mut self) -> Result<String, String> {
        let mut out = String::new();
        while let Some(c) = self.peek() {
            if is_ident_char(c) || c == '-' {
                out.push(c);
                self.pos += 1;
            } else if c == '\\' {
                self.pos += 1;
                // CSS escape: up to six hex digits, or one escaped character.
                let mut hex = String::new();
                while hex.len() < 6 {
                    if let Some(h) = self.peek() {
                        if h.is_ascii_hexdigit() {
                            hex.push(h);
                            self.pos += 1;
                            continue;
                        }
                    }
                    break;
                }
                if !hex.is_empty() {
                    if self.peek() == Some(' ') {
                        self.pos += 1;
                    }
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                } else if let Some(ch) = self.bump() {
                    out.push(ch);
                }
            } else {
                break;
            }
        }
        if out.is_empty() {
            Err("expected a CSS identifier".into())
        } else {
            Ok(out)
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        let quote = self.bump().ok_or_else(|| "expected a string".to_string())?;
        if quote != '"' && quote != '\'' {
            return Err("expected a quoted CSS string".into());
        }
        let mut out = String::new();
        while let Some(c) = self.bump() {
            if c == quote {
                return Ok(out);
            }
            if c == '\\' {
                if let Some(n) = self.bump() {
                    if n.is_ascii_hexdigit() {
                        let mut hex = String::new();
                        hex.push(n);
                        while hex.len() < 6 {
                            if let Some(h) = self.peek() {
                                if h.is_ascii_hexdigit() {
                                    hex.push(h);
                                    self.pos += 1;
                                    continue;
                                }
                            }
                            break;
                        }
                        if self.peek() == Some(' ') {
                            self.pos += 1;
                        }
                        if let Ok(code) = u32::from_str_radix(&hex, 16) {
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            }
                        }
                    } else if n != '\n' {
                        out.push(n);
                    }
                }
            } else {
                out.push(c);
            }
        }
        Err("unterminated CSS string".into())
    }

    /// Parse a comma separated selector list. If `in_parens`, stop at `)`.
    fn parse_list(&mut self, in_parens: bool) -> Result<SelectorList, String> {
        let mut selectors = Vec::new();
        loop {
            self.skip_ws();
            selectors.push(self.parse_complex()?);
            self.skip_ws();
            if self.peek() == Some(',') {
                self.pos += 1;
                continue;
            }
            if in_parens && self.peek() == Some(')') {
                self.pos += 1;
                break;
            }
            if self.peek().is_none() {
                break;
            }
            if self.peek() == Some(')') {
                return Err("unexpected `)` in CSS selector".into());
            }
            return Err(format!(
                "unexpected `{}` in CSS selector",
                self.peek().unwrap_or('?')
            ));
        }
        Ok(SelectorList { selectors })
    }

    fn parse_complex(&mut self) -> Result<ComplexSelector, String> {
        let mut parts = Vec::new();
        let first = self.parse_compound()?;
        parts.push((Combinator::Descendant, first));
        loop {
            let ws = {
                let before = self.pos;
                self.skip_ws();
                self.pos != before
            };
            match self.peek() {
                Some('>') => {
                    self.pos += 1;
                    self.skip_ws();
                    parts.push((Combinator::Child, self.parse_compound()?));
                }
                Some('+') => {
                    self.pos += 1;
                    self.skip_ws();
                    parts.push((Combinator::AdjacentSibling, self.parse_compound()?));
                }
                Some('~') => {
                    self.pos += 1;
                    self.skip_ws();
                    parts.push((Combinator::GeneralSibling, self.parse_compound()?));
                }
                Some(',') | Some(')') | None => break,
                Some(_) if ws => {
                    parts.push((Combinator::Descendant, self.parse_compound()?));
                }
                Some(_) => break,
            }
        }
        Ok(ComplexSelector { parts })
    }

    fn parse_compound(&mut self) -> Result<CompoundSelector, String> {
        let mut tag = None;
        let mut universal = false;
        let mut tests = Vec::new();
        match self.peek() {
            Some('*') => {
                self.pos += 1;
                universal = true;
            }
            Some(c) if is_ident_start(c) || c == '-' || c == '\\' => {
                tag = Some(self.parse_ident()?);
            }
            _ => {}
        }
        loop {
            match self.peek() {
                Some('#') => {
                    self.pos += 1;
                    tests.push(SimpleSelector::Id(self.parse_ident()?));
                }
                Some('.') => {
                    self.pos += 1;
                    tests.push(SimpleSelector::Class(self.parse_ident()?));
                }
                Some('[') => {
                    self.pos += 1;
                    tests.push(self.parse_attr()?);
                }
                Some(':') => {
                    self.pos += 1;
                    if self.peek() == Some(':') {
                        // Pseudo elements never match in the non-rendered DOM.
                        self.pos += 1;
                        let _ = self.parse_ident();
                        if self.peek() == Some('(') {
                            let _ = self.parse_balanced_arg();
                        }
                        tests.push(SimpleSelector::Never);
                    } else {
                        tests.push(self.parse_pseudo()?);
                    }
                }
                _ => break,
            }
        }
        if tag.is_none() && !universal && tests.is_empty() {
            return Err(format!(
                "expected a CSS selector but found `{}`",
                self.peek().unwrap_or('?')
            ));
        }
        Ok(CompoundSelector {
            tag,
            universal,
            tests,
        })
    }

    fn parse_attr(&mut self) -> Result<SimpleSelector, String> {
        self.skip_ws();
        let name = self.parse_ident()?;
        self.skip_ws();
        if self.peek() == Some(']') {
            self.pos += 1;
            return Ok(SimpleSelector::Attr {
                name,
                op: None,
                value: None,
                case_insensitive: false,
            });
        }
        let op = match (self.peek(), self.peek_at(1)) {
            (Some('='), _) => {
                self.pos += 1;
                AttrOp::Equals
            }
            (Some('~'), Some('=')) => {
                self.pos += 2;
                AttrOp::Includes
            }
            (Some('|'), Some('=')) => {
                self.pos += 2;
                AttrOp::DashMatch
            }
            (Some('^'), Some('=')) => {
                self.pos += 2;
                AttrOp::Prefix
            }
            (Some('$'), Some('=')) => {
                self.pos += 2;
                AttrOp::Suffix
            }
            (Some('*'), Some('=')) => {
                self.pos += 2;
                AttrOp::Substring
            }
            _ => return Err(format!("invalid attribute operator in CSS selector for `{}`", name)),
        };
        self.skip_ws();
        let value = match self.peek() {
            Some('"') | Some('\'') => self.parse_string()?,
            Some(_) => self.parse_ident()?,
            None => return Err("expected attribute value in CSS selector".into()),
        };
        self.skip_ws();
        let mut case_insensitive = false;
        if let Some(c) = self.peek() {
            if c.eq_ignore_ascii_case(&'i') {
                case_insensitive = true;
                self.pos += 1;
                self.skip_ws();
            } else if c.eq_ignore_ascii_case(&'s') {
                self.pos += 1;
                self.skip_ws();
            }
        }
        if self.peek() != Some(']') {
            return Err("expected `]` after CSS attribute selector".into());
        }
        self.pos += 1;
        Ok(SimpleSelector::Attr {
            name,
            op: Some(op),
            value: Some(value),
            case_insensitive,
        })
    }

    fn parse_pseudo(&mut self) -> Result<SimpleSelector, String> {
        let name = self.parse_ident()?.to_ascii_lowercase();
        let pseudo = if self.peek() == Some('(') {
            let arg = self.parse_balanced_arg()?;
            match name.as_str() {
                "not" => PseudoClass::Not(parse_css(&arg)?),
                "is" | "where" | "matches" | "-webkit-any" => PseudoClass::Is(parse_css(&arg)?),
                "has" => PseudoClass::Has(parse_css(&arg)?),
                "nth-child" => {
                    let (a, b) = parse_nth(&arg)?;
                    PseudoClass::NthChild(a, b)
                }
                "nth-last-child" => {
                    let (a, b) = parse_nth(&arg)?;
                    PseudoClass::NthLastChild(a, b)
                }
                "nth-of-type" => {
                    let (a, b) = parse_nth(&arg)?;
                    PseudoClass::NthOfType(a, b)
                }
                "nth-last-of-type" => {
                    let (a, b) = parse_nth(&arg)?;
                    PseudoClass::NthLastOfType(a, b)
                }
                "contains" => PseudoClass::Contains(strip_quotes(arg.trim())),
                "lang" => PseudoClass::Lang(strip_quotes(arg.trim()).to_ascii_lowercase()),
                // Functional pseudo-classes that depend on user interaction or
                // other state never match in a one-shot scraper.
                _ => PseudoClass::Unknown(format!("{}({})", name, arg)),
            }
        } else {
            match name.as_str() {
                "first-child" => PseudoClass::FirstChild,
                "last-child" => PseudoClass::LastChild,
                "only-child" => PseudoClass::OnlyChild,
                "first-of-type" => PseudoClass::FirstOfType,
                "last-of-type" => PseudoClass::LastOfType,
                "only-of-type" => PseudoClass::OnlyOfType,
                "empty" => PseudoClass::Empty,
                "root" => PseudoClass::Root,
                "checked" => PseudoClass::Checked,
                "disabled" => PseudoClass::Disabled,
                "enabled" => PseudoClass::Enabled,
                "link" | "any-link" => PseudoClass::Link,
                "scope" => PseudoClass::Scope,
                _ => PseudoClass::Unknown(name),
            }
        };
        Ok(SimpleSelector::Pseudo(pseudo))
    }

    /// Consume a parenthesized pseudo-class argument, returning its contents.
    fn parse_balanced_arg(&mut self) -> Result<String, String> {
        if self.peek() != Some('(') {
            return Err("expected `(` in CSS selector".into());
        }
        self.pos += 1;
        let mut out = String::new();
        let mut depth = 1usize;
        while let Some(c) = self.bump() {
            match c {
                '(' => {
                    depth += 1;
                    out.push(c);
                }
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                    out.push(c);
                }
                '"' | '\'' => {
                    let quote = c;
                    out.push(c);
                    while let Some(s) = self.bump() {
                        out.push(s);
                        if s == '\\' {
                            if let Some(esc) = self.bump() {
                                out.push(esc);
                            }
                        } else if s == quote {
                            break;
                        }
                    }
                }
                _ => out.push(c),
            }
        }
        Err("unterminated CSS pseudo-class argument".into())
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || !c.is_ascii()
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-' || !c.is_ascii()
}

fn strip_quotes(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 {
        let b = t.as_bytes();
        if (b[0] == b'"' && b[t.len() - 1] == b'"') || (b[0] == b'\'' && b[t.len() - 1] == b'\'') {
            return t[1..t.len() - 1].to_string();
        }
    }
    t.to_string()
}

fn parse_nth(arg: &str) -> Result<(i64, i64), String> {
    let s: String = arg.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    if s == "odd" {
        return Ok((2, 1));
    }
    if s == "even" {
        return Ok((2, 0));
    }
    if let Ok(b) = s.parse::<i64>() {
        return Ok((0, b));
    }
    let npos = s.find('n').ok_or_else(|| format!("invalid nth-expression `{}`", arg))?;
    let a_part = &s[..npos];
    let a = match a_part {
        "" | "+" => 1,
        "-" => -1,
        other => other
            .parse::<i64>()
            .map_err(|_| format!("invalid nth-expression `{}`", arg))?,
    };
    let rest = &s[npos + 1..];
    let b = if rest.is_empty() {
        0
    } else {
        rest.parse::<i64>()
            .map_err(|_| format!("invalid nth-expression `{}`", arg))?
    };
    Ok((a, b))
}

fn nth_matches(a: i64, b: i64, pos: i64) -> bool {
    if a == 0 {
        pos == b
    } else {
        let diff = pos - b;
        diff % a == 0 && diff / a >= 0
    }
}

pub fn query_selector_all(root: &NodeRef, selector: &SelectorList) -> Vec<NodeRef> {
    let scope = root.clone();
    let mut out = Vec::new();
    for node in root.descendants() {
        if node.is_element() && selector.matches(&node, &scope) {
            out.push(node);
        }
    }
    out
}

pub fn select(root: &NodeRef, css: &str) -> Result<Vec<NodeRef>, String> {
    let list = parse_css(css)?;
    Ok(query_selector_all(root, &list))
}

impl SelectorList {
    pub fn matches(&self, node: &NodeRef, scope: &NodeRef) -> bool {
        self.selectors
            .iter()
            .any(|s| s.matches(node, scope))
    }
}

impl ComplexSelector {
    pub fn matches(&self, node: &NodeRef, scope: &NodeRef) -> bool {
        if !node.is_element() || self.parts.is_empty() {
            return false;
        }
        self.match_from(self.parts.len() - 1, node, scope)
    }

    fn match_from(&self, idx: usize, node: &NodeRef, scope: &NodeRef) -> bool {
        if !self.parts[idx].1.matches(node, scope) {
            return false;
        }
        if idx == 0 {
            return true;
        }
        let comb = self.parts[idx].0;
        match comb {
            Combinator::Child => match node.parent() {
                Some(p) if p.is_element() && self.match_from(idx - 1, &p, scope) => true,
                _ => false,
            },
            Combinator::Descendant => {
                let mut cur = node.parent();
                while let Some(p) = cur {
                    if p.is_element() && self.match_from(idx - 1, &p, scope) {
                        return true;
                    }
                    cur = p.parent();
                }
                false
            }
            Combinator::AdjacentSibling => match prev_element_sibling(node) {
                Some(p) => self.match_from(idx - 1, &p, scope),
                None => false,
            },
            Combinator::GeneralSibling => {
                let mut cur = prev_element_sibling(node);
                while let Some(p) = cur {
                    if self.match_from(idx - 1, &p, scope) {
                        return true;
                    }
                    cur = prev_element_sibling(&p);
                }
                false
            }
        }
    }
}

impl CompoundSelector {
    pub fn matches(&self, node: &NodeRef, scope: &NodeRef) -> bool {
        if !node.is_element() {
            return false;
        }
        if let Some(tag) = &self.tag {
            let ln = node.local_name();
            let is_html = node.format() == InputFormat::Html;
            if !(if is_html {
                ln.eq_ignore_ascii_case(tag)
            } else {
                ln == *tag
            }) {
                return false;
            }
        }
        self.tests.iter().all(|t| t.matches(node, scope))
    }
}

fn elements_of_parent(node: &NodeRef) -> Vec<NodeRef> {
    match node.parent() {
        Some(p) => p.children().into_iter().filter(|c| c.is_element()).collect(),
        None => vec![node.clone()],
    }
}

fn prev_element_sibling(node: &NodeRef) -> Option<NodeRef> {
    let p = node.parent()?;
    let sibs: Vec<NodeRef> = p.children().into_iter().filter(|c| c.is_element()).collect();
    let pos = sibs.iter().position(|c| c == node)?;
    if pos > 0 {
        Some(sibs[pos - 1].clone())
    } else {
        None
    }
}

impl SimpleSelector {
    pub fn matches(&self, node: &NodeRef, scope: &NodeRef) -> bool {
        match self {
            SimpleSelector::Id(id) => node.attr_ci("id") == Some(id.as_str()),
            SimpleSelector::Class(class) => node
                .attr_ci("class")
                .map(|v| v.split_whitespace().any(|c| c == class))
                .unwrap_or(false),
            SimpleSelector::Attr {
                name,
                op,
                value,
                case_insensitive,
            } => {
                let av = match node.attr_ci(name) {
                    Some(v) => v,
                    None => return false,
                };
                let (op, value) = match op {
                    Some(op) => (op, value.as_deref().unwrap_or("")),
                    None => return true,
                };
                let unequal = |a: &str, b: &str| {
                    if *case_insensitive {
                        a.to_ascii_lowercase() != b.to_ascii_lowercase()
                    } else {
                        a != b
                    }
                };
                let starts = |a: &str, b: &str| {
                    if *case_insensitive {
                        a.to_ascii_lowercase().starts_with(&b.to_ascii_lowercase())
                    } else {
                        a.starts_with(b)
                    }
                };
                let ends = |a: &str, b: &str| {
                    if *case_insensitive {
                        a.to_ascii_lowercase().ends_with(&b.to_ascii_lowercase())
                    } else {
                        a.ends_with(b)
                    }
                };
                let contains = |a: &str, b: &str| {
                    if *case_insensitive {
                        a.to_ascii_lowercase().contains(&b.to_ascii_lowercase())
                    } else {
                        a.contains(b)
                    }
                };
                match op {
                    AttrOp::Equals => !unequal(av, value),
                    AttrOp::Includes => av.split_whitespace().any(|w| !unequal(w, value)),
                    AttrOp::DashMatch => {
                        !unequal(av, value)
                            || (av.len() > value.len()
                                && av.starts_with(value)
                                && av.as_bytes().get(value.len()) == Some(&b'-'))
                    }
                    AttrOp::Prefix => starts(av, value),
                    AttrOp::Suffix => ends(av, value),
                    AttrOp::Substring => contains(av, value),
                }
            }
            SimpleSelector::Pseudo(p) => p.matches(node, scope),
            SimpleSelector::Never => false,
        }
    }
}

impl PseudoClass {
    pub fn matches(&self, node: &NodeRef, scope: &NodeRef) -> bool {
        match self {
            PseudoClass::FirstChild => elements_of_parent(node).first() == Some(node),
            PseudoClass::LastChild => elements_of_parent(node).last() == Some(node),
            PseudoClass::OnlyChild => {
                let e = elements_of_parent(node);
                e.len() == 1 && e[0] == *node
            }
            PseudoClass::NthChild(a, b) => {
                let e = elements_of_parent(node);
                match e.iter().position(|n| n == node) {
                    Some(i) => nth_matches(*a, *b, i as i64 + 1),
                    None => false,
                }
            }
            PseudoClass::NthLastChild(a, b) => {
                let e = elements_of_parent(node);
                match e.iter().position(|n| n == node) {
                    Some(i) => nth_matches(*a, *b, (e.len() - i) as i64),
                    None => false,
                }
            }
            PseudoClass::FirstOfType => {
                let name = node.local_name();
                elements_of_parent(node)
                    .into_iter()
                    .find(|n| n.local_name() == name)
                    .map(|n| n == *node)
                    .unwrap_or(false)
            }
            PseudoClass::LastOfType => {
                let name = node.local_name();
                elements_of_parent(node)
                    .into_iter()
                    .filter(|n| n.local_name() == name)
                    .last()
                    .map(|n| n == *node)
                    .unwrap_or(false)
            }
            PseudoClass::OnlyOfType => {
                let name = node.local_name();
                let e: Vec<NodeRef> = elements_of_parent(node)
                    .into_iter()
                    .filter(|n| n.local_name() == name)
                    .collect();
                e.len() == 1 && e[0] == *node
            }
            PseudoClass::NthOfType(a, b) => {
                let name = node.local_name();
                let e: Vec<NodeRef> = elements_of_parent(node)
                    .into_iter()
                    .filter(|n| n.local_name() == name)
                    .collect();
                match e.iter().position(|n| n == node) {
                    Some(i) => nth_matches(*a, *b, i as i64 + 1),
                    None => false,
                }
            }
            PseudoClass::NthLastOfType(a, b) => {
                let name = node.local_name();
                let e: Vec<NodeRef> = elements_of_parent(node)
                    .into_iter()
                    .filter(|n| n.local_name() == name)
                    .collect();
                match e.iter().position(|n| n == node) {
                    Some(i) => nth_matches(*a, *b, (e.len() - i) as i64),
                    None => false,
                }
            }
            PseudoClass::Empty => node.children().iter().all(|c| {
                !c.is_element()
                    && !(c.is_text() && !c.node().value.is_empty())
            }),
            PseudoClass::Root => match node.parent() {
                Some(p) => p.is_document(),
                None => true,
            },
            PseudoClass::Not(list) => !list.matches(node, scope),
            PseudoClass::Is(list) => list.matches(node, scope),
            PseudoClass::Has(list) => node
                .descendants()
                .iter()
                .any(|n| n.is_element() && list.matches(n, scope)),
            PseudoClass::Contains(text) => node.string_value().contains(text),
            PseudoClass::Lang(lang) => {
                let mut cur = Some(node.clone());
                while let Some(c) = cur {
                    if let Some(v) = c.attr_ci("lang").or_else(|| c.attr_ci("xml:lang")) {
                        let v = v.to_ascii_lowercase();
                        return v == *lang || v.starts_with(&format!("{}-", lang));
                    }
                    cur = c.parent();
                }
                false
            }
            PseudoClass::Checked => node.attr_ci("checked").is_some() || node.attr_ci("selected").is_some(),
            PseudoClass::Disabled => node.attr_ci("disabled").is_some(),
            PseudoClass::Enabled => node.attr_ci("disabled").is_none(),
            PseudoClass::Link => {
                matches!(node.local_name().to_ascii_lowercase().as_str(), "a" | "area" | "link")
                    && node.attr_ci("href").is_some()
            }
            PseudoClass::Scope => node == scope,
            PseudoClass::Unknown(_) => false,
        }
    }
}
