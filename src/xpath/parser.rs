//! Recursive-descent parser for XPath 3.x / XQuery 3.x and the Xidel JSONiq
//! extensions.

use std::collections::HashMap;

use crate::dom::resolve_entity;
use crate::value::Item;
use crate::xpath::ast::*;
use crate::xpath::lexer::{find_matching_brace, tokenize_at, Tok, Token};

#[derive(Clone, Copy, Debug)]
pub struct ParseOptions {
    pub allow_assignments: bool,
    pub allow_json_literals: bool,
    pub allow_json_objects: bool,
    pub allow_dot_notation: bool,
    pub allow_extended_strings: bool,
    pub allow_pattern_bindings: bool,
    pub allow_arrays: bool,
    pub allow_maps: bool,
}

impl ParseOptions {
    pub fn xidel() -> ParseOptions {
        ParseOptions {
            allow_assignments: true,
            allow_json_literals: true,
            allow_json_objects: true,
            allow_dot_notation: true,
            allow_extended_strings: true,
            allow_pattern_bindings: true,
            allow_arrays: true,
            allow_maps: true,
        }
    }
}

pub fn parse_query(src: &str) -> Result<Expr, String> {
    parse_query_with_options(src, ParseOptions::xidel())
}

pub fn parse_query_with_options(src: &str, options: ParseOptions) -> Result<Expr, String> {
    parse_query_with_options_and_namespaces(src, options, &HashMap::new())
}

pub fn parse_query_with_options_and_namespaces(
    src: &str,
    options: ParseOptions,
    initial_namespaces: &HashMap<String, String>,
) -> Result<Expr, String> {
    let mut p = Parser::new_with_options(src, options);
    for (prefix, uri) in initial_namespaces {
        p.namespaces.insert(prefix.clone(), uri.clone());
    }
    let expr = p.parse_prolog_and_body()?;
    let _ = p.eat_tok(&Tok::Semicolon);
    let tok = p.peek()?;
    if tok.kind != Tok::Eof {
        return Err(format!(
            "unexpected {} at offset {} in expression",
            tok.kind.describe(),
            tok.start
        ));
    }
    Ok(expr)
}

/// Parse an enclosed expression (e.g. a function body or `{}` in a constructor).
pub fn parse_expr_source(src: &str) -> Result<Expr, String> {
    parse_expr_source_with_options(src, ParseOptions::xidel())
}

pub fn parse_expr_source_with_options(src: &str, options: ParseOptions) -> Result<Expr, String> {
    parse_expr_source_with_context(src, options, &HashMap::new(), None)
}

fn parse_expr_source_with_context(
    src: &str,
    options: ParseOptions,
    namespaces: &HashMap<String, String>,
    default_element_namespace: Option<&str>,
) -> Result<Expr, String> {
    let mut p = Parser::new_with_options(src, options);
    p.namespaces = namespaces.clone();
    p.default_element_namespace = default_element_namespace.map(|s| s.to_string());
    let expr = p.parse_expr()?;
    let tok = p.peek()?;
    if tok.kind != Tok::Eof {
        return Err(format!(
            "unexpected {} at offset {} in enclosed expression `{}`",
            tok.kind.describe(),
            tok.start,
            src
        ));
    }
    Ok(expr)
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    namespaces: HashMap<String, String>,
    default_element_namespace: Option<String>,
    boundary_space_preserve: Option<bool>,
    options: ParseOptions,
}

impl<'a> Parser<'a> {
    fn new_with_options(src: &'a str, options: ParseOptions) -> Parser<'a> {
        let mut namespaces = HashMap::new();
        namespaces.insert(
            "xml".to_string(),
            "http://www.w3.org/XML/1998/namespace".to_string(),
        );
        Parser {
            src,
            pos: 0,
            namespaces,
            default_element_namespace: None,
            boundary_space_preserve: None,
            options,
        }
    }

    fn resolve_constructor_names(&self, ctor: &mut NodeCtor) -> Result<(), String> {
        fn static_string(expr: &Expr) -> Option<String> {
            match expr {
                Expr::Literal(Item::String(s)) => Some(s.clone()),
                Expr::StringCtor(parts) => {
                    let mut out = String::new();
                    for part in parts {
                        match part {
                            CtorPart::Text(s) => out.push_str(s),
                            CtorPart::Expr(_) => return None,
                        }
                    }
                    Some(out)
                }
                _ => None,
            }
        }
        fn resolve_name(
            name: &str,
            namespaces: &HashMap<String, String>,
            default_element_ns: Option<&str>,
            attribute: bool,
        ) -> Result<String, String> {
            let (prefix, local) = match name.split_once(':') {
                Some((prefix, local)) => (Some(prefix), local),
                None => (None, name),
            };
            if let Some(prefix) = prefix {
                let uri = namespaces
                    .get(prefix)
                    .ok_or_else(|| format!("undeclared namespace prefix `{}`", prefix))?;
                if uri.is_empty() {
                    Ok(local.to_string())
                } else {
                    Ok(format!("Q{{{}}}{}:{}", uri, prefix, local))
                }
            } else if !attribute {
                match default_element_ns {
                    Some(uri) if !uri.is_empty() => Ok(format!("Q{{{}}}{}", uri, local)),
                    _ => Ok(local.to_string()),
                }
            } else {
                Ok(local.to_string())
            }
        }
        fn walk(
            ctor: &mut NodeCtor,
            namespaces: &HashMap<String, String>,
            default_element_ns: Option<&str>,
        ) -> Result<(), String> {
            match ctor {
                NodeCtor::Element {
                    name,
                    attrs,
                    children,
                } => {
                    let mut scoped = namespaces.clone();
                    let mut default_ns = default_element_ns.map(|s| s.to_string());
                    for attr in attrs.iter() {
                        if attr.name == "xmlns" {
                            default_ns = static_string(&attr.value);
                        } else if let Some(prefix) = attr.name.strip_prefix("xmlns:") {
                            if let Some(uri) = static_string(&attr.value) {
                                scoped.insert(prefix.to_string(), uri);
                            }
                        }
                    }
                    *name = resolve_name(
                        name,
                        &scoped,
                        default_ns.as_deref(),
                        false,
                    )?;
                    for attr in attrs.iter_mut() {
                        if attr.name == "xmlns" || attr.name.starts_with("xmlns:") {
                            continue;
                        }
                        attr.name = resolve_name(
                            &attr.name,
                            &scoped,
                            default_ns.as_deref(),
                            true,
                        )?;
                    }
                    for child in children.iter_mut() {
                        if let Expr::Constructor(child_ctor) = child {
                            walk(child_ctor, &scoped, default_ns.as_deref())?;
                        }
                    }
                }
                NodeCtor::ComputedElement {
                    name_static: Some(name),
                    ..
                } => {
                    *name = resolve_name(name, namespaces, default_element_ns, false)?;
                }
                NodeCtor::Attribute { name, .. } => {
                    *name = resolve_name(name, namespaces, default_element_ns, true)?;
                }
                _ => {}
            }
            Ok(())
        }
        let mut namespaces = self.namespaces.clone();
        namespaces.insert(
            "xml".to_string(),
            "http://www.w3.org/XML/1998/namespace".to_string(),
        );
        walk(
            ctor,
            &namespaces,
            self.default_element_namespace.as_deref(),
        )
    }

    fn apply_boundary_space(&self, ctor: &mut NodeCtor) {
        if self.boundary_space_preserve != Some(false) {
            return;
        }
        fn strip(ctor: &mut NodeCtor) {
            if let NodeCtor::Element { children, .. } = ctor {
                children.retain(|child| {
                    !matches!(child, Expr::Literal(Item::String(s)) if s.trim().is_empty())
                });
                for child in children {
                    if let Expr::Constructor(child_ctor) = child {
                        strip(child_ctor);
                    }
                }
            }
        }
        strip(ctor);
    }

    fn apply_version_declaration(&mut self, version: &str) {
        let version = version.trim().to_ascii_lowercase();
        let (base, suffix) = match version.split_once('-') {
            Some((base, suffix)) => (base, suffix),
            None => (version.as_str(), ""),
        };
        match suffix {
            "xidel" => {
                self.options = ParseOptions::xidel();
            }
            "jsoniq" => {
                self.options.allow_assignments = false;
                self.options.allow_extended_strings = false;
                self.options.allow_pattern_bindings = false;
                self.options.allow_json_literals = true;
                self.options.allow_json_objects = true;
                self.options.allow_arrays = true;
                self.options.allow_maps = true;
            }
            _ => {
                // A plain XQuery version disables Xidel/JSONiq extensions.
                self.options.allow_assignments = false;
                self.options.allow_json_literals = false;
                self.options.allow_json_objects = false;
                self.options.allow_dot_notation = false;
                self.options.allow_extended_strings = false;
                self.options.allow_pattern_bindings = false;
                self.options.allow_arrays = base == "3.1";
                self.options.allow_maps = base == "3.1";
            }
        }
    }

    /// Resolve an element/attribute name test using the static namespace
    /// declarations in scope.  Encoding a resolved element name as
    /// `Q{uri}local` lets the evaluator compare namespace URIs instead of
    /// merely matching local names.  Unprefixed names without a default
    /// element namespace retain Xidel's local-name matching behavior.
    fn resolve_name_test(
        &self,
        prefix: Option<&str>,
        local: &str,
        attribute: bool,
    ) -> Result<String, String> {
        if let Some(prefix) = prefix {
            if prefix.is_empty() {
                return Ok(local.to_string());
            }
            let uri = self
                .namespaces
                .get(prefix)
                .ok_or_else(|| format!("undeclared namespace prefix `{}`", prefix))?;
            if uri.is_empty() {
                Ok(local.to_string())
            } else {
                Ok(format!("Q{{{}}}{}", uri, local))
            }
        } else if !attribute {
            if let Some(uri) = &self.default_element_namespace {
                if !uri.is_empty() {
                    return Ok(format!("Q{{{}}}{}", uri, local));
                }
            }
            Ok(local.to_string())
        } else {
            Ok(local.to_string())
        }
    }

    fn resolve_prefix_uri(&self, prefix: &str) -> Result<String, String> {
        self.namespaces
            .get(prefix)
            .cloned()
            .ok_or_else(|| format!("undeclared namespace prefix `{}`", prefix))
    }

    fn peek(&self) -> Result<Token, String> {
        tokenize_at(self.src, self.pos)
    }

    fn peek_ahead(&self, n: usize) -> Result<Token, String> {
        let mut p = self.pos;
        for _ in 0..n {
            let t = tokenize_at(self.src, p)?;
            p = t.end;
        }
        tokenize_at(self.src, p)
    }

    fn advance(&mut self) -> Result<Token, String> {
        let t = self.peek()?;
        self.pos = t.end;
        Ok(t)
    }

    fn at(&self, kind: &Tok) -> Result<bool, String> {
        Ok(&self.peek()?.kind == kind)
    }

    fn at_name(&self, name: &str) -> Result<bool, String> {
        Ok(self.peek()?.kind.is_name(name))
    }

    fn eat_tok(&mut self, kind: &Tok) -> Result<bool, String> {
        if &self.peek()?.kind == kind {
            self.advance()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn eat_name(&mut self, name: &str) -> Result<bool, String> {
        if self.at_name(name)? {
            self.advance()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn expect_tok(&mut self, kind: &Tok) -> Result<Token, String> {
        let t = self.peek()?;
        if &t.kind == kind {
            self.advance()
        } else {
            Err(format!(
                "expected {} but found {} at offset {}",
                kind.describe(),
                t.kind.describe(),
                t.start
            ))
        }
    }

    fn expect_name(&mut self, name: &str) -> Result<(), String> {
        let t = self.peek()?;
        if t.kind.is_name(name) {
            self.advance()?;
            Ok(())
        } else {
            Err(format!(
                "expected `{}` but found {} at offset {}",
                name,
                t.kind.describe(),
                t.start
            ))
        }
    }

    fn parse_name(&mut self) -> Result<String, String> {
        let t = self.peek()?;
        match t.kind {
            Tok::Name(n) => {
                self.advance()?;
                Ok(n)
            }
            _ => Err(format!(
                "expected a name but found {} at offset {}",
                t.kind.describe(),
                t.start
            )),
        }
    }

    fn parse_qname(&mut self) -> Result<String, String> {
        let first = self.parse_name()?;
        if self.at(&Tok::Colon)? {
            let t2 = self.peek_ahead(1)?;
            if let Tok::Name(second) = t2.kind {
                self.advance()?; // colon
                self.advance()?; // name
                return Ok(format!("{}:{}", first, second));
            }
        }
        Ok(first)
    }

    /// Parse a variable name, including the Clark notation `Q{uri}local`
    /// used for the standard `err:code` variables in `catch` expressions.
    fn parse_var_name(&mut self) -> Result<String, String> {
        let t = self.peek()?;
        if t.kind.is_name("Q") {
            let brace = self.peek_ahead(1)?;
            if brace.kind == Tok::LBrace {
                let end = find_matching_brace(self.src, brace.start)?;
                let uri = &self.src[brace.start + 1..end];
                let local = tokenize_at(self.src, end + 1)?;
                if let Tok::Name(local_name) = local.kind {
                    self.pos = local.end;
                    return Ok(format!("Q{{{}}}{}", uri, local_name));
                }
                return Err(format!(
                    "expected a local name after Q{{...}} at offset {}",
                    end + 1
                ));
            }
        }
        self.parse_qname()
    }

    // -----------------------------------------------------------------
    // Prolog
    // -----------------------------------------------------------------

    fn parse_prolog_and_body(&mut self) -> Result<Expr, String> {
        // Optional version declaration.  Plain versions select the strict
        // XQuery syntax mode; `-xidel` and `-jsoniq` suffixes re-enable the
        // corresponding extension families.
        let mut declared_version = None;
        if self.at_name("xquery")? && self.peek_ahead(1)?.kind.is_name("version") {
            self.advance()?;
            self.advance()?;
            let version = match self.advance()?.kind {
                Tok::String(s) | Tok::ExtString(s) => s,
                other => {
                    return Err(format!(
                        "expected a version string after `xquery version`, found {}",
                        other.describe()
                    ));
                }
            };
            declared_version = Some(version.clone());
            self.apply_version_declaration(&version);
            self.consume_until_semicolon()?;
        }
        let mut prolog = Prolog {
            version: declared_version,
            ..Prolog::default()
        };
        while self.at_name("declare")? || self.at_name("import")? {
            if self.at_name("declare")? {
                self.advance()?;
                self.parse_declaration(&mut prolog)?;
            } else {
                self.advance()?;
                self.parse_import(&mut prolog)?;
            }
        }
        let body = if self.peek()?.kind == Tok::Eof {
            Expr::Empty
        } else {
            self.parse_expr()?
        };
        if prolog.is_empty() && prolog.version.is_none() {
            Ok(body)
        } else {
            Ok(Expr::Prolog {
                prolog,
                body: Box::new(body),
            })
        }
    }

    fn consume_until_semicolon(&mut self) -> Result<(), String> {
        loop {
            let t = self.peek()?;
            if t.kind == Tok::Semicolon {
                self.advance()?;
                return Ok(());
            }
            if t.kind == Tok::Eof {
                return Ok(());
            }
            self.advance()?;
        }
    }

    fn parse_declaration(&mut self, prolog: &mut Prolog) -> Result<(), String> {
        let t = self.peek()?;
        match t.kind {
            Tok::Name(ref n) if n == "namespace" => {
                self.advance()?;
                let prefix = self.parse_name()?;
                self.expect_tok(&Tok::Eq)?;
                let uri = match self.advance()?.kind {
                    Tok::String(s) => s,
                    Tok::ExtString(s) => s,
                    _ => return Err("expected namespace URI string".into()),
                };
                self.namespaces.insert(prefix.clone(), uri.clone());
                prolog.namespaces.push((prefix, uri));
                let _ = self.eat_tok(&Tok::Semicolon)?;
                Ok(())
            }
            Tok::Name(ref n) if n == "default" => {
                self.advance()?;
                if self.eat_name("element")? {
                    self.expect_name("namespace")?;
                    if let Tok::String(s) = self.advance()?.kind {
                        self.default_element_namespace = Some(s.clone());
                        prolog.default_element_namespace = Some(s);
                    }
                } else if self.eat_name("function")? {
                    self.expect_name("namespace")?;
                    if let Tok::String(s) = self.advance()?.kind {
                        prolog.default_function_namespace = Some(s);
                    }
                } else if self.eat_name("collation")? {
                    if let Tok::String(s) = self.advance()?.kind {
                        prolog.default_collation = Some(s);
                    }
                } else if self.eat_name("order")? {
                    self.expect_name("empty")?;
                    if !self.eat_name("greatest")? {
                        self.expect_name("least")?;
                    }
                }
                let _ = self.eat_tok(&Tok::Semicolon)?;
                Ok(())
            }
            Tok::Name(ref n) if n == "base-uri" => {
                self.advance()?;
                if let Tok::String(s) = self.advance()?.kind {
                    prolog.base_uri = Some(s);
                }
                let _ = self.eat_tok(&Tok::Semicolon)?;
                Ok(())
            }
            Tok::Name(ref n) if n == "boundary-space" => {
                self.advance()?;
                let preserve = if self.eat_name("preserve")? {
                    true
                } else {
                    self.expect_name("strip")?;
                    false
                };
                prolog.boundary_space_preserve = Some(preserve);
                self.boundary_space_preserve = Some(preserve);
                let _ = self.eat_tok(&Tok::Semicolon)?;
                Ok(())
            }
            Tok::Name(ref n) if n == "ordering" => {
                self.advance()?;
                let ordered = if self.eat_name("ordered")? {
                    true
                } else {
                    self.expect_name("unordered")?;
                    false
                };
                prolog.ordering_ordered = Some(ordered);
                let _ = self.eat_tok(&Tok::Semicolon)?;
                Ok(())
            }
            Tok::Name(ref n) if n == "construction" => {
                self.advance()?;
                let preserve = if self.eat_name("preserve")? {
                    true
                } else {
                    self.expect_name("strip")?;
                    false
                };
                prolog.construction_preserve = Some(preserve);
                let _ = self.eat_tok(&Tok::Semicolon)?;
                Ok(())
            }
            Tok::Name(ref n) if n == "copy-namespaces" => {
                self.advance()?;
                let preserve = if self.eat_name("no-preserve")? {
                    false
                } else {
                    self.expect_name("preserve")?;
                    true
                };
                prolog.copy_namespaces_preserve = Some(preserve);
                if self.eat_tok(&Tok::Comma)? {
                    if self.eat_name("no-inherit")? {
                        prolog.copy_namespaces_inherit = Some(false);
                    } else {
                        self.expect_name("inherit")?;
                        prolog.copy_namespaces_inherit = Some(true);
                    }
                }
                let _ = self.eat_tok(&Tok::Semicolon)?;
                Ok(())
            }
            Tok::Name(ref n) if n == "context" => {
                self.advance()?;
                self.expect_name("item")?;
                let mut type_name = None;
                if self.eat_name("as")? {
                    type_name = Some(self.skip_type_until(
                        &["external"],
                        &[Tok::Assign, Tok::Semicolon],
                    )?);
                }
                prolog.context_item_type = type_name;
                if self.eat_name("external")? {
                    prolog.context_item_external = true;
                } else if self.eat_tok(&Tok::Assign)? {
                    prolog.context_item = Some(Box::new(self.parse_expr()?));
                }
                self.expect_tok(&Tok::Semicolon)?;
                Ok(())
            }
            Tok::Name(ref n) if n == "option" => {
                self.advance()?;
                let name = self.parse_qname()?;
                let value = match self.advance()?.kind {
                    Tok::String(s) | Tok::ExtString(s) => s,
                    _ => return Err("expected a string value for `declare option`".into()),
                };
                prolog.options.push((name, value));
                let _ = self.eat_tok(&Tok::Semicolon)?;
                Ok(())
            }
            Tok::Name(ref n) if n == "decimal-format" => {
                self.advance()?;
                // Decimal-format property sets are retained for future
                // formatting support; parse to the terminating semicolon.
                let start = self.pos;
                self.consume_until_semicolon()?;
                let raw = self.src[start..self.pos].trim().trim_end_matches(';').trim();
                prolog.decimal_formats.push(raw.to_string());
                Ok(())
            }
            Tok::Name(ref n) if n == "variable" => {
                self.advance()?;
                self.expect_tok(&Tok::Dollar)?;
                let name = self.parse_qname()?;
                let mut type_name = None;
                if self.eat_name("as")? {
                    type_name = Some(self.skip_type_until(&["external"], &[Tok::Assign, Tok::Semicolon])?);
                }
                let mut decl = VarDecl {
                    name,
                    external: false,
                    expr: None,
                    type_name,
                };
                if self.eat_name("external")? {
                    decl.external = true;
                    if self.eat_tok(&Tok::Assign)? {
                        decl.expr = Some(self.parse_expr()?);
                    }
                } else if self.eat_tok(&Tok::Assign)? {
                    decl.expr = Some(self.parse_expr()?);
                }
                self.expect_tok(&Tok::Semicolon)?;
                prolog.variables.push(decl);
                Ok(())
            }
            Tok::Name(ref n) if n == "function" => {
                self.advance()?;
                let name = self.parse_qname()?;
                let params = self.parse_param_list()?;
                if self.eat_name("as")? {
                    let _ = self.skip_type_until(&[], &[Tok::LBrace])?;
                }
                self.expect_tok(&Tok::LBrace)?;
                let body = self.parse_expr()?;
                self.expect_tok(&Tok::RBrace)?;
                self.expect_tok(&Tok::Semicolon)?;
                prolog.functions.push(FunctionDecl {
                    name,
                    params,
                    return_type: None,
                    body,
                });
                Ok(())
            }
            _ => self.consume_until_semicolon(),
        }
    }

    fn parse_import(&mut self, prolog: &mut Prolog) -> Result<(), String> {
        // import module [namespace prefix =] "uri" [at "loc", ...];
        let mut imp = ModuleImport {
            prefix: None,
            uri: String::new(),
            locations: Vec::new(),
        };
        if self.eat_name("module")? {
            if self.eat_name("namespace")? {
                imp.prefix = Some(self.parse_name()?);
                self.expect_tok(&Tok::Eq)?;
            }
            if let Tok::String(s) = self.advance()?.kind {
                imp.uri = s;
            }
            if self.eat_name("at")? {
                loop {
                    if let Tok::String(s) = self.advance()?.kind {
                        imp.locations.push(s);
                    }
                    if !self.eat_tok(&Tok::Comma)? {
                        break;
                    }
                }
            }
            prolog.imports.push(imp);
        }
        self.consume_until_semicolon()
    }

    fn skip_type_until(&mut self, stop_names: &[&str], stop_toks: &[Tok]) -> Result<String, String> {
        let start = self.peek()?.start;
        let mut end = start;
        let mut depth = 0i32;
        loop {
            let t = self.peek()?;
            if t.kind == Tok::Eof {
                end = t.start;
                break;
            }
            if depth == 0 {
                if stop_toks.contains(&t.kind) {
                    break;
                }
                if let Tok::Name(ref n) = t.kind {
                    if stop_names.iter().any(|s| s == n) {
                        break;
                    }
                }
            }
            match t.kind {
                Tok::LParen | Tok::LBracket => depth += 1,
                Tok::RParen | Tok::RBracket => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                Tok::LBrace if depth == 0 => break,
                Tok::LBrace => {}
                _ => {}
            }
            end = t.end;
            self.advance()?;
        }
        if end <= start {
            Ok(String::new())
        } else {
            Ok(self.src[start..end].to_string())
        }
    }

    fn parse_param_list(&mut self) -> Result<Vec<Param>, String> {
        self.expect_tok(&Tok::LParen)?;
        let mut params = Vec::new();
        if self.eat_tok(&Tok::RParen)? {
            return Ok(params);
        }
        loop {
            self.expect_tok(&Tok::Dollar)?;
            let name = self.parse_qname()?;
            let mut type_name = None;
            if self.eat_name("as")? {
                type_name = Some(self.skip_type_until(&[], &[Tok::Comma, Tok::RParen])?);
            }
            params.push(Param {
                name,
                type_name,
                default: None,
            });
            if self.eat_tok(&Tok::Comma)? {
                continue;
            }
            break;
        }
        self.expect_tok(&Tok::RParen)?;
        Ok(params)
    }

    // -----------------------------------------------------------------
    // Expressions
    // -----------------------------------------------------------------

    fn parse_expr(&mut self) -> Result<Expr, String> {
        let first = self.parse_expr_single()?;
        if self.at(&Tok::Comma)? {
            let mut items = vec![first];
            while self.eat_tok(&Tok::Comma)? {
                if self.at(&Tok::RParen)? || self.at(&Tok::RBracket)? || self.at(&Tok::RBrace)? {
                    break;
                }
                items.push(self.parse_expr_single()?);
            }
            Ok(Expr::Sequence(items))
        } else {
            Ok(first)
        }
    }

    fn direct_assignment_lookahead(&self) -> Result<Option<(String, usize)>, String> {
        // [ $ ] QName :=  -- tokens to skip
        let mut off = 0usize;
        let t0 = self.peek_ahead(0)?;
        if t0.kind == Tok::Dollar {
            off = 1;
        }
        let t = self.peek_ahead(off)?;
        let first = match &t.kind {
            Tok::Name(n) => n.clone(),
            _ => return Ok(None),
        };
        off += 1;
        let mut name = first;
        let t2 = self.peek_ahead(off)?;
        if t2.kind == Tok::Colon {
            let t3 = self.peek_ahead(off + 1)?;
            if let Tok::Name(second) = t3.kind {
                name = format!("{}:{}", name, second);
                off += 2;
            }
        }
        let ta = self.peek_ahead(off)?;
        if ta.kind == Tok::Assign {
            Ok(Some((name, off + 1)))
        } else {
            Ok(None)
        }
    }

    fn parse_expr_single(&mut self) -> Result<Expr, String> {
        // Assignment forms starting with a name (with or without `$`).
        if self.options.allow_assignments {
            if let Some((name, tokens)) = self.direct_assignment_lookahead()? {
                for _ in 0..tokens {
                    self.advance()?;
                }
                let value = self.parse_expr_single()?;
                return Ok(Expr::Assign {
                    target: AssignTarget::Var(name),
                    value: Box::new(value),
                });
            }
        }
        let t = self.peek()?;
        let t1 = self.peek_ahead(1)?;
        if let Tok::Name(ref n) = t.kind {
            match n.as_str() {
                "if" if t1.kind == Tok::LParen => return self.parse_if(),
                "switch" if t1.kind == Tok::LParen => return self.parse_switch(),
                "typeswitch" if t1.kind == Tok::LParen => return self.parse_typeswitch(),
                "try" if t1.kind == Tok::LBrace => return self.parse_try_catch(),
                "let"
                    if t1.kind == Tok::Dollar
                        || (t1.kind == Tok::Lt && self.options.allow_pattern_bindings) =>
                {
                    return self.parse_flwor()
                }
                "for"
                    if t1.kind == Tok::Dollar
                        || (t1.kind == Tok::Lt && self.options.allow_pattern_bindings)
                        || t1.kind.is_name("tumbling")
                        || t1.kind.is_name("sliding") =>
                {
                    return self.parse_flwor()
                }
                "some" | "every" if t1.kind == Tok::Dollar => return self.parse_quantified(),
                _ => {}
            }
        }
        let expr = self.parse_or()?;
        if self.at(&Tok::Assign)? {
            if !self.options.allow_assignments {
                return Err("assignment expressions are disabled in standard XQuery mode".into());
            }
            self.advance()?;
            let target = self.expr_to_assign_target(expr)?;
            let value = self.parse_expr_single()?;
            return Ok(Expr::Assign {
                target,
                value: Box::new(value),
            });
        }
        Ok(expr)
    }

    fn expr_to_assign_target(&self, expr: Expr) -> Result<AssignTarget, String> {
        fn collect(expr: &Expr, path: &mut Vec<LookupKey>) -> Option<String> {
            match expr {
                Expr::Var(n) => Some(n.clone()),
                Expr::Lookup { base, key } => {
                    let root = collect(base, path)?;
                    path.push(key.clone());
                    Some(root)
                }
                Expr::DynamicCall { base, args } => {
                    if args.len() != 1 {
                        return None;
                    }
                    let key = literal_lookup_key(&args[0])?;
                    let root = collect(base, path)?;
                    path.push(key);
                    Some(root)
                }
                Expr::Filter { base, predicates } => {
                    if predicates.len() != 1 {
                        return None;
                    }
                    let key = literal_lookup_key(&predicates[0])?;
                    let root = collect(base, path)?;
                    path.push(key);
                    Some(root)
                }
                _ => None,
            }
        }
        let mut path = Vec::new();
        match collect(&expr, &mut path) {
            Some(root) if !path.is_empty() => Ok(AssignTarget::Property { root_var: root, path }),
            Some(root) => Ok(AssignTarget::Var(root)),
            None => Err("invalid assignment target; expected a variable or an object/array lookup on a variable".into()),
        }
    }

    fn parse_if(&mut self) -> Result<Expr, String> {
        self.expect_name("if")?;
        self.expect_tok(&Tok::LParen)?;
        let cond = self.parse_expr()?;
        self.expect_tok(&Tok::RParen)?;
        self.expect_name("then")?;
        let then_expr = self.parse_expr_single()?;
        self.expect_name("else")?;
        let else_expr = self.parse_expr_single()?;
        Ok(Expr::If {
            cond: Box::new(cond),
            then_expr: Box::new(then_expr),
            else_expr: Box::new(else_expr),
        })
    }

    fn parse_switch(&mut self) -> Result<Expr, String> {
        self.expect_name("switch")?;
        self.expect_tok(&Tok::LParen)?;
        let operand = self.parse_expr()?;
        self.expect_tok(&Tok::RParen)?;
        let mut cases = Vec::new();
        while self.eat_name("case")? {
            let mut values = vec![self.parse_expr_single()?];
            while self.eat_name("case")? {
                values.push(self.parse_expr_single()?);
            }
            self.expect_name("return")?;
            let result = self.parse_expr_single()?;
            cases.push((values, result));
        }
        let default = if self.eat_name("default")? {
            self.expect_name("return")?;
            Some(Box::new(self.parse_expr_single()?))
        } else {
            None
        };
        Ok(Expr::Switch {
            operand: Box::new(operand),
            cases,
            default,
        })
    }

    fn parse_typeswitch(&mut self) -> Result<Expr, String> {
        self.expect_name("typeswitch")?;
        self.expect_tok(&Tok::LParen)?;
        let operand = self.parse_expr()?;
        self.expect_tok(&Tok::RParen)?;
        let mut cases = Vec::new();
        while self.eat_name("case")? {
            let var = if self.eat_tok(&Tok::Dollar)? {
                let name = self.parse_var_name()?;
                self.expect_name("as")?;
                Some(name)
            } else {
                None
            };
            let type_name = self.skip_type_until(&["return"], &[])?;
            self.expect_name("return")?;
            let expr = self.parse_expr_single()?;
            cases.push(TypeswitchCase {
                var,
                type_name,
                expr,
            });
        }
        let default = if self.eat_name("default")? {
            let var = if self.eat_tok(&Tok::Dollar)? {
                Some(self.parse_var_name()?)
            } else {
                None
            };
            self.expect_name("return")?;
            Some(TypeswitchDefault {
                var,
                expr: Box::new(self.parse_expr_single()?),
            })
        } else {
            None
        };
        if cases.is_empty() && default.is_none() {
            return Err("typeswitch requires at least one case or a default branch".into());
        }
        Ok(Expr::Typeswitch {
            operand: Box::new(operand),
            cases,
            default,
        })
    }

    fn parse_try_catch(&mut self) -> Result<Expr, String> {
        self.expect_name("try")?;
        self.expect_tok(&Tok::LBrace)?;
        let body = self.parse_expr()?;
        self.expect_tok(&Tok::RBrace)?;
        let mut catches = Vec::new();
        while self.eat_name("catch")? {
            let test = if self.eat_tok(&Tok::Star)? {
                ErrorTest::Wildcard
            } else {
                ErrorTest::Name(self.parse_qname()?)
            };
            self.expect_tok(&Tok::LBrace)?;
            let expr = self.parse_expr()?;
            self.expect_tok(&Tok::RBrace)?;
            catches.push(CatchClause { test, expr });
        }
        if catches.is_empty() {
            return Err("try expression requires at least one catch clause".into());
        }
        Ok(Expr::TryCatch {
            body: Box::new(body),
            catches,
        })
    }

    /// Parse Xidel's pattern bindings in `let`/`for` clauses:
    /// `let <a>{$x}</a> := expr` and `for <a>{$x}</a> in expr`.
    fn parse_pattern_binding(&mut self, for_binding: bool) -> Result<(String, Expr), String> {
        let start = self.peek()?.start;
        let mut pos = start;
        let mut brace_depth = 0usize;
        loop {
            let t = tokenize_at(self.src, pos)?;
            match &t.kind {
                Tok::Eof => {
                    return Err(format!(
                        "unterminated pattern binding at offset {}",
                        start
                    ));
                }
                Tok::LBrace => brace_depth += 1,
                Tok::RBrace => brace_depth = brace_depth.saturating_sub(1),
                _ => {}
            }
            let is_end = if for_binding {
                t.kind.is_name("in")
            } else {
                t.kind == Tok::Assign
            };
            if brace_depth == 0 && is_end {
                let pattern = self.src[start..t.start].trim().to_string();
                if pattern.is_empty() {
                    return Err("empty pattern binding".into());
                }
                self.pos = t.start;
                if for_binding {
                    self.expect_name("in")?;
                } else {
                    self.expect_tok(&Tok::Assign)?;
                }
                let expr = self.parse_expr_single()?;
                return Ok((pattern, expr));
            }
            pos = t.end;
        }
    }

    fn parse_flwor(&mut self) -> Result<Expr, String> {
        let mut clauses = Vec::new();
        loop {
            if self.eat_name("for")? {
                if self.options.allow_pattern_bindings && self.peek()?.kind == Tok::Lt {
                    let (pattern, expr) = self.parse_pattern_binding(true)?;
                    clauses.push(FlworClause::ForPattern { pattern, expr });
                } else {
                    let bindings = self.parse_for_bindings()?;
                    clauses.push(FlworClause::For { bindings });
                }
            } else if self.eat_name("let")? {
                if self.options.allow_pattern_bindings && self.peek()?.kind == Tok::Lt {
                    let (pattern, expr) = self.parse_pattern_binding(false)?;
                    clauses.push(FlworClause::LetPattern { pattern, expr });
                } else {
                    let mut bindings = Vec::new();
                    loop {
                        self.expect_tok(&Tok::Dollar)?;
                        let name = self.parse_qname()?;
                        if self.eat_name("as")? {
                            let _ = self.skip_type_until(&[], &[Tok::Assign])?;
                        }
                        self.expect_tok(&Tok::Assign)?;
                        let expr = self.parse_expr_single()?;
                        bindings.push((name, expr));
                        if self.eat_tok(&Tok::Comma)? {
                            continue;
                        }
                        break;
                    }
                    clauses.push(FlworClause::Let { bindings });
                }
            } else if self.eat_name("where")? {
                let expr = self.parse_expr_single()?;
                clauses.push(FlworClause::Where(expr));
            } else if self.at_name("group")? && self.peek_ahead(1)?.kind.is_name("by") {
                self.advance()?;
                self.advance()?;
                let mut specs = Vec::new();
                loop {
                    self.expect_tok(&Tok::Dollar)?;
                    let name = self.parse_var_name()?;
                    let expr = if self.eat_tok(&Tok::Assign)? {
                        self.parse_expr_single()?
                    } else {
                        Expr::Var(name.clone())
                    };
                    specs.push(GroupSpec { name, expr });
                    if self.eat_tok(&Tok::Comma)? {
                        continue;
                    }
                    break;
                }
                clauses.push(FlworClause::GroupBy(specs));
            } else if self.eat_name("order")? {
                self.expect_name("by")?;
                let specs = self.parse_order_specs()?;
                clauses.push(FlworClause::OrderBy(specs));
            } else if self.at_name("stable")? && self.peek_ahead(1)?.kind.is_name("order") {
                self.advance()?;
                self.expect_name("order")?;
                self.expect_name("by")?;
                let specs = self.parse_order_specs()?;
                clauses.push(FlworClause::OrderBy(specs));
            } else if self.eat_name("count")? {
                self.expect_tok(&Tok::Dollar)?;
                let name = self.parse_qname()?;
                clauses.push(FlworClause::Count(name));
            } else if self.eat_name("return")? {
                // XQuery's ReturnClause takes an ExprSingle; a following
                // top-level comma belongs to the surrounding sequence, not to
                // the FLWOR return expression.
                let return_expr = self.parse_expr_single()?;
                return Ok(Expr::Flwor {
                    clauses,
                    return_expr: Box::new(return_expr),
                });
            } else {
                let t = self.peek()?;
                return Err(format!(
                    "expected a FLWOR clause or `return` but found {} at offset {}",
                    t.kind.describe(),
                    t.start
                ));
            }
        }
    }

    fn parse_for_bindings(&mut self) -> Result<Vec<ForBinding>, String> {
        let mut bindings = Vec::new();
        loop {
            if self.at_name("tumbling")? || self.at_name("sliding")? {
                let kind = self.advance()?.kind;
                let sliding = matches!(kind, Tok::Name(ref s) if s == "sliding");
                self.expect_name("window")?;
                self.expect_tok(&Tok::Dollar)?;
                let name = self.parse_qname()?;
                self.expect_name("in")?;
                let expr = self.parse_expr_single()?;
                let mut start_item = None;
                let mut start_at = None;
                let mut start_previous = None;
                let mut start_next = None;
                let mut start_when = parse_expr_source("true()")?;
                let mut end_item = None;
                let mut end_at = None;
                let mut end_previous = None;
                let mut end_next = None;
                let mut end_when = None;
                if self.eat_name("start")? {
                    if self.eat_tok(&Tok::Dollar)? {
                        start_item = Some(self.parse_qname()?);
                    }
                    if self.eat_name("at")? {
                        self.expect_tok(&Tok::Dollar)?;
                        start_at = Some(self.parse_qname()?);
                    }
                    for _ in 0..2 {
                        if self.eat_name("previous")? {
                            self.expect_tok(&Tok::Dollar)?;
                            start_previous = Some(self.parse_qname()?);
                        } else if self.eat_name("next")? {
                            self.expect_tok(&Tok::Dollar)?;
                            start_next = Some(self.parse_qname()?);
                        } else {
                            break;
                        }
                    }
                    self.expect_name("when")?;
                    start_when = self.parse_expr_single()?;
                }
                if self.eat_name("end")? {
                    if self.eat_tok(&Tok::Dollar)? {
                        end_item = Some(self.parse_qname()?);
                    }
                    if self.eat_name("at")? {
                        self.expect_tok(&Tok::Dollar)?;
                        end_at = Some(self.parse_qname()?);
                    }
                    for _ in 0..2 {
                        if self.eat_name("previous")? {
                            self.expect_tok(&Tok::Dollar)?;
                            end_previous = Some(self.parse_qname()?);
                        } else if self.eat_name("next")? {
                            self.expect_tok(&Tok::Dollar)?;
                            end_next = Some(self.parse_qname()?);
                        } else {
                            break;
                        }
                    }
                    self.expect_name("when")?;
                    end_when = Some(self.parse_expr_single()?);
                }
                bindings.push(ForBinding {
                    name,
                    at: None,
                    allowing_empty: false,
                    expr,
                    window: Some(WindowSpec {
                        sliding,
                        start_item,
                        start_at,
                        start_previous,
                        start_next,
                        start_when,
                        end_item,
                        end_at,
                        end_previous,
                        end_next,
                        end_when,
                    }),
                });
                if self.eat_tok(&Tok::Comma)? {
                    continue;
                }
                break;
            }
            self.expect_tok(&Tok::Dollar)?;
            let name = self.parse_qname()?;
            let mut type_name = None;
            if self.eat_name("as")? {
                type_name = Some(self.skip_type_until(&["in", "at", "allowing"], &[])?);
            }
            let _ = type_name;
            let mut at = None;
            let mut allowing_empty = false;
            if self.eat_name("at")? {
                self.expect_tok(&Tok::Dollar)?;
                at = Some(self.parse_qname()?);
            }
            if self.eat_name("allowing")? {
                self.expect_name("empty")?;
                allowing_empty = true;
            }
            self.expect_name("in")?;
            let expr = self.parse_expr_single()?;
            bindings.push(ForBinding {
                name,
                at,
                allowing_empty,
                expr,
                window: None,
            });
            if self.eat_tok(&Tok::Comma)? {
                continue;
            }
            break;
        }
        Ok(bindings)
    }

    fn parse_order_specs(&mut self) -> Result<Vec<OrderSpec>, String> {
        let mut specs = Vec::new();
        loop {
            let expr = self.parse_expr_single()?;
            let mut descending = false;
            let mut empty_greatest = false;
            if self.eat_name("ascending")? {
                descending = false;
            } else if self.eat_name("descending")? {
                descending = true;
            }
            if self.eat_name("empty")? {
                if self.eat_name("greatest")? {
                    empty_greatest = true;
                } else {
                    self.expect_name("least")?;
                }
            }
            if self.eat_name("collation")? {
                let _ = self.advance()?;
            }
            specs.push(OrderSpec {
                expr,
                descending,
                empty_greatest,
            });
            if self.eat_tok(&Tok::Comma)? {
                continue;
            }
            break;
        }
        Ok(specs)
    }

    fn parse_quantified(&mut self) -> Result<Expr, String> {
        let every = self.at_name("every")?;
        self.advance()?;
        let mut bindings = Vec::new();
        loop {
            self.expect_tok(&Tok::Dollar)?;
            let name = self.parse_qname()?;
            if self.eat_name("as")? {
                let _ = self.skip_type_until(&["in"], &[])?;
            }
            self.expect_name("in")?;
            let expr = self.parse_expr_single()?;
            bindings.push(ForBinding {
                name,
                at: None,
                allowing_empty: false,
                expr,
                window: None,
            });
            if self.eat_tok(&Tok::Comma)? {
                continue;
            }
            break;
        }
        self.expect_name("satisfies")?;
        let satisfies = self.parse_expr_single()?;
        Ok(Expr::Quantified {
            every,
            bindings,
            satisfies: Box::new(satisfies),
        })
    }

    // -----------------------------------------------------------------
    // Operators
    // -----------------------------------------------------------------

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_and()?;
        while self.eat_name("or")? {
            let rhs = self.parse_and()?;
            lhs = Expr::Binary {
                op: BinaryOp::Or,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_comparison()?;
        while self.eat_name("and")? {
            let rhs = self.parse_comparison()?;
            lhs = Expr::Binary {
                op: BinaryOp::And,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_comparison(&mut self) -> Result<Expr, String> {
        let lhs = self.parse_string_concat()?;
        let t = self.peek()?;
        let op = match &t.kind {
            Tok::Eq => Some(BinaryOp::Eq),
            Tok::Ne => Some(BinaryOp::Ne),
            Tok::Lt => Some(BinaryOp::Lt),
            Tok::Le => Some(BinaryOp::Le),
            Tok::Gt => Some(BinaryOp::Gt),
            Tok::Ge => Some(BinaryOp::Ge),
            Tok::LtLt => Some(BinaryOp::Before),
            Tok::GtGt => Some(BinaryOp::After),
            Tok::Name(n) => match n.as_str() {
                "eq" => Some(BinaryOp::ValueEq),
                "ne" => Some(BinaryOp::ValueNe),
                "lt" => Some(BinaryOp::ValueLt),
                "le" => Some(BinaryOp::ValueLe),
                "gt" => Some(BinaryOp::ValueGt),
                "ge" => Some(BinaryOp::ValueGe),
                "is" => Some(BinaryOp::Is),
                _ => None,
            },
            _ => None,
        };
        if let Some(op) = op {
            self.advance()?;
            let rhs = self.parse_string_concat()?;
            Ok(Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            })
        } else {
            Ok(lhs)
        }
    }

    fn parse_string_concat(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_range()?;
        while self.eat_tok(&Tok::DoublePipe)? {
            let rhs = self.parse_range()?;
            lhs = Expr::Binary {
                op: BinaryOp::Concat,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_range(&mut self) -> Result<Expr, String> {
        let lhs = self.parse_additive()?;
        if self.eat_name("to")? {
            let rhs = self.parse_additive()?;
            Ok(Expr::Range {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            })
        } else {
            Ok(lhs)
        }
    }

    fn parse_additive(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_multiplicative()?;
        loop {
            if self.eat_tok(&Tok::Plus)? {
                let rhs = self.parse_multiplicative()?;
                lhs = Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                };
            } else if self.eat_tok(&Tok::Minus)? {
                let rhs = self.parse_multiplicative()?;
                lhs = Expr::Binary {
                    op: BinaryOp::Sub,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                };
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_union()?;
        loop {
            if self.eat_tok(&Tok::Star)? {
                let rhs = self.parse_union()?;
                lhs = Expr::Binary {
                    op: BinaryOp::Mul,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                };
            } else if self.at_name("div")? {
                self.advance()?;
                let rhs = self.parse_union()?;
                lhs = Expr::Binary {
                    op: BinaryOp::Div,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                };
            } else if self.at_name("idiv")? {
                self.advance()?;
                let rhs = self.parse_union()?;
                lhs = Expr::Binary {
                    op: BinaryOp::Idiv,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                };
            } else if self.at_name("mod")? {
                self.advance()?;
                let rhs = self.parse_union()?;
                lhs = Expr::Binary {
                    op: BinaryOp::Mod,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                };
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_union(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = if self.eat_tok(&Tok::Pipe)? {
                Some(BinaryOp::Union)
            } else if self.at_name("union")? {
                self.advance()?;
                Some(BinaryOp::Union)
            } else if self.at_name("intersect")? {
                self.advance()?;
                Some(BinaryOp::Intersect)
            } else if self.at_name("except")? {
                self.advance()?;
                Some(BinaryOp::Except)
            } else {
                None
            };
            if let Some(op) = op {
                let rhs = self.parse_unary()?;
                lhs = Expr::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                };
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.eat_tok(&Tok::Minus)? {
            let e = self.parse_unary()?;
            return Ok(Expr::Unary {
                op: UnaryOp::Minus,
                expr: Box::new(e),
            });
        }
        if self.eat_tok(&Tok::Plus)? {
            let e = self.parse_unary()?;
            return Ok(Expr::Unary {
                op: UnaryOp::Plus,
                expr: Box::new(e),
            });
        }
        self.parse_value_expr()
    }

    fn parse_value_expr(&mut self) -> Result<Expr, String> {
        // XPath 3.x cast / instance-of expressions can follow a unary operand.
        let mut expr = self.parse_simple_map()?;
        loop {
            if self.eat_name("castable")? {
                self.expect_name("as")?;
                let type_name = self.parse_qname()?;
                let optional = self.eat_tok(&Tok::Question)?;
                expr = Expr::Cast {
                    expr: Box::new(expr),
                    type_name,
                    optional,
                    castable: true,
                };
            } else if self.eat_name("cast")? {
                self.expect_name("as")?;
                let type_name = self.parse_qname()?;
                let optional = self.eat_tok(&Tok::Question)?;
                expr = Expr::Cast {
                    expr: Box::new(expr),
                    type_name,
                    optional,
                    castable: false,
                };
            } else if self.eat_name("instance")? {
                self.expect_name("of")?;
                let type_name = self.parse_type_name_loose()?;
                expr = Expr::InstanceOf {
                    expr: Box::new(expr),
                    type_name,
                    negated: false,
                };
            } else if self.at_name("treat")? && self.peek_ahead(1)?.kind.is_name("as") {
                self.advance()?;
                self.advance()?;
                let _ = self.parse_type_name_loose()?;
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_type_name_loose(&mut self) -> Result<String, String> {
        let start = self.peek()?.start;
        let mut depth = 0i32;
        let mut end = start;
        loop {
            let t = self.peek()?;
            if t.kind == Tok::Eof {
                break;
            }
            if depth == 0 {
                match t.kind {
                    Tok::Comma | Tok::RParen | Tok::RBracket | Tok::RBrace | Tok::Semicolon => break,
                    Tok::Name(ref n)
                        if matches!(
                            n.as_str(),
                            "and" | "or" | "return" | "then" | "else" | "satisfies" | "in"
                        ) =>
                    {
                        break
                    }
                    _ => {}
                }
            }
            match t.kind {
                Tok::LParen => {
                    depth += 1;
                    self.advance()?;
                }
                Tok::RParen => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    self.advance()?;
                }
                Tok::Name(_) | Tok::Colon | Tok::Question | Tok::Star | Tok::Dot => {
                    self.advance()?;
                }
                _ => break,
            }
            end = t.end;
        }
        Ok(if end > start {
            self.src[start..end].to_string()
        } else {
            String::new()
        })
    }

    fn parse_simple_map(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_arrow()?;
        while self.eat_tok(&Tok::Bang)? {
            let rhs = self.parse_arrow()?;
            lhs = Expr::SimpleMap {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_arrow(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_path()?;
        while self.eat_tok(&Tok::Arrow)? {
            // Arrow function specifier: QName or variable or parenthesized expr.
            let t = self.peek()?;
            let spec = if t.kind == Tok::Dollar {
                self.advance()?;
                let name = self.parse_qname()?;
                Expr::Var(name)
            } else if matches!(t.kind, Tok::Name(_)) {
                let name = self.parse_qname()?;
                Expr::FunctionCall {
                    name,
                    args: Vec::new(),
                }
            } else if t.kind == Tok::LParen {
                self.advance()?;
                let spec = self.parse_expr()?;
                self.expect_tok(&Tok::RParen)?;
                // spec is the target function followed by its argument list:
                // grouped as (f) gives a function item, then args follow.
                let args = if self.at(&Tok::LParen)? {
                    self.parse_args()?
                } else {
                    Vec::new()
                };
                expr = match spec {
                    Expr::FunctionCall { name, args: mut a } => {
                        let mut all = vec![expr];
                        all.append(&mut a);
                        all.extend(args);
                        Expr::FunctionCall { name, args: all }
                    }
                    other => Expr::DynamicCall {
                        base: Box::new(other),
                        args: {
                            let mut all = vec![expr];
                            all.extend(args);
                            all
                        },
                    },
                };
                continue;
            } else {
                return Err(format!(
                    "expected a function name after `=>` but found {}",
                    t.kind.describe()
                ));
            };
            let mut args = if self.at(&Tok::LParen)? {
                self.parse_args()?
            } else {
                Vec::new()
            };
            args.insert(0, expr);
            expr = match spec {
                Expr::FunctionCall { name, .. } => Expr::FunctionCall { name, args },
                other => Expr::DynamicCall {
                    base: Box::new(other),
                    args,
                },
            };
        }
        Ok(expr)
    }

    // -----------------------------------------------------------------
    // Paths
    // -----------------------------------------------------------------

    fn parse_path(&mut self) -> Result<Expr, String> {
        let t = self.peek()?;
        if t.kind == Tok::Slash || t.kind == Tok::SlashSlash {
            let double = t.kind == Tok::SlashSlash;
            self.advance()?;
            let mut steps = Vec::new();
            if double {
                steps.push(Step {
                    axis: Axis::DescendantOrSelf,
                    test: NodeTest::AnyNode,
                    predicates: Vec::new(),
                expr: None,});
            }
            if self.starts_step_expr()? {
                self.parse_relative_steps(&mut steps)?;
            } else if steps.is_empty() {
                // bare `/`
            }
            return Ok(Expr::Path {
                base: PathBase::Root,
                steps,
            });
        }
        if self.starts_step()? {
            let mut steps = Vec::new();
            self.parse_relative_steps(&mut steps)?;
            return Ok(Expr::Path {
                base: PathBase::Context,
                steps,
            });
        }
        let base = self.parse_postfix()?;
        if self.at(&Tok::Slash)? || self.at(&Tok::SlashSlash)? {
            let double = self.at(&Tok::SlashSlash)?;
            self.advance()?;
            let mut steps = Vec::new();
            if double {
                steps.push(Step {
                    axis: Axis::DescendantOrSelf,
                    test: NodeTest::AnyNode,
                    predicates: Vec::new(),
                expr: None,});
            }
            if !self.starts_step_expr()? {
                return Err(format!(
                    "expected a path step after `/` but found {}",
                    self.peek()?.kind.describe()
                ));
            }
            self.parse_relative_steps(&mut steps)?;
            return Ok(Expr::Path {
                base: PathBase::Expr(Box::new(base)),
                steps,
            });
        }
        Ok(base)
    }

    fn starts_step(&self) -> Result<bool, String> {
        let t0 = self.peek()?;
        let t1 = self.peek_ahead(1)?;
        match &t0.kind {
            Tok::At | Tok::Star | Tok::DotDot => Ok(true),
            Tok::Dot => {
                let adjacent_name = matches!(&t1.kind, Tok::Name(_)) && t1.start == t0.end;
                // `.` followed by a call/lookup/predicate is a primary
                // expression with a postfix, not the self step.
                let postfix = t1.kind == Tok::LParen || t1.kind == Tok::LBracket;
                Ok(!adjacent_name && !postfix)
            }
            Tok::Name(name) => {
                if t1.kind == Tok::ColonColon {
                    return Ok(true);
                }
                if t1.kind == Tok::LParen {
                    return Ok(is_kind_test_name(name));
                }
                if t1.kind == Tok::LBrace {
                    // map/array/computed constructors
                    return Ok(false);
                }
                if t1.kind == Tok::Colon {
                    let t2 = self.peek_ahead(2)?;
                    if t2.kind == Tok::Star {
                        return Ok(true);
                    }
                    if let Tok::Name(_) = t2.kind {
                        let t3 = self.peek_ahead(3)?;
                        if t3.kind == Tok::LParen || t3.kind == Tok::Hash {
                            return Ok(false);
                        }
                        return Ok(true);
                    }
                    return Ok(false);
                }
                if t1.kind == Tok::Hash {
                    return Ok(false);
                }
                if self.options.allow_json_literals
                    && matches!(name.as_str(), "true" | "false" | "null")
                {
                    return Ok(false);
                }
                if matches!(name.as_str(), "map" | "array") && t1.kind == Tok::LBrace {
                    return Ok(false);
                }
                if matches!(
                    name.as_str(),
                    "element" | "attribute" | "processing-instruction"
                ) && matches!(t1.kind, Tok::Name(_) | Tok::Dollar | Tok::LBrace)
                {
                    return Ok(false);
                }
                if matches!(name.as_str(), "text" | "comment" | "document") && t1.kind == Tok::LBrace {
                    return Ok(false);
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Whether a path segment starts here, including general XPath 3 step
    /// expressions such as `(text())`, `doc(...)` or a literal.
    fn starts_step_expr(&self) -> Result<bool, String> {
        if self.starts_step()? {
            return Ok(true);
        }
        let t = self.peek()?;
        match &t.kind {
            Tok::LParen
            | Tok::Dollar
            | Tok::String(_)
            | Tok::ExtString(_)
            | Tok::Number(_)
            | Tok::LBracket
            | Tok::LBrace
            | Tok::Lt => Ok(true),
            Tok::Dot => {
                // `.name` or `.(...)` handled as a primary postfix expression.
                Ok(true)
            }
            Tok::Name(_) => {
                let t1 = self.peek_ahead(1)?;
                Ok(t1.kind == Tok::LParen || t1.kind == Tok::Hash)
            }
            _ => Ok(false),
        }
    }

    fn parse_step_or_expr(&mut self) -> Result<Step, String> {
        if self.starts_step()? {
            self.parse_step()
        } else {
            let e = self.parse_postfix()?;
            Ok(Step {
                axis: Axis::Child,
                test: NodeTest::AnyNode,
                predicates: Vec::new(),
                expr: Some(Box::new(e)),
            })
        }
    }

    fn parse_relative_steps(&mut self, steps: &mut Vec<Step>) -> Result<(), String> {
        loop {
            steps.push(self.parse_step_or_expr()?);
            if self.at(&Tok::SlashSlash)? {
                self.advance()?;
                steps.push(Step {
                    axis: Axis::DescendantOrSelf,
                    test: NodeTest::AnyNode,
                    predicates: Vec::new(),
                    expr: None,
                });
                if !self.starts_step_expr()? {
                    return Err(format!(
                        "expected a path step after `//` but found {}",
                        self.peek()?.kind.describe()
                    ));
                }
                continue;
            }
            if self.at(&Tok::Slash)? {
                self.advance()?;
                if !self.starts_step_expr()? {
                    return Err(format!(
                        "expected a path step after `/` but found {}",
                        self.peek()?.kind.describe()
                    ));
                }
                continue;
            }
            break;
        }
        Ok(())
    }

    fn parse_step(&mut self) -> Result<Step, String> {
        let t = self.peek()?;
        let axis: Axis;
        if t.kind == Tok::Dot {
            self.advance()?;
            let predicates = self.parse_predicates()?;
            return Ok(Step {
                axis: Axis::SelfAxis,
                test: NodeTest::AnyNode,
                predicates,
            expr: None,});
        }
        if t.kind == Tok::DotDot {
            self.advance()?;
            let predicates = self.parse_predicates()?;
            return Ok(Step {
                axis: Axis::Parent,
                test: NodeTest::AnyNode,
                predicates,
            expr: None,});
        }
        if t.kind == Tok::At {
            self.advance()?;
            let test = self.parse_node_test(true)?;
            let predicates = self.parse_predicates()?;
            return Ok(Step {
                axis: Axis::Attribute,
                test,
                predicates,
            expr: None,});
        }
        if let Tok::Name(n) = &t.kind {
            if self.peek_ahead(1)?.kind == Tok::ColonColon {
                let axis_name = n.clone();
                self.advance()?;
                self.advance()?;
                axis = match axis_name.as_str() {
                    "child" => Axis::Child,
                    "descendant" => Axis::Descendant,
                    "descendant-or-self" => Axis::DescendantOrSelf,
                    "attribute" => Axis::Attribute,
                    "self" => Axis::SelfAxis,
                    "parent" => Axis::Parent,
                    "ancestor" => Axis::Ancestor,
                    "ancestor-or-self" => Axis::AncestorOrSelf,
                    "following-sibling" => Axis::FollowingSibling,
                    "preceding-sibling" => Axis::PrecedingSibling,
                    "following" => Axis::Following,
                    "preceding" => Axis::Preceding,
                    "namespace" => {
                        return Err("the namespace axis is not supported".into());
                    }
                    other => return Err(format!("unknown XPath axis `{}`", other)),
                };
                let test = self.parse_node_test(axis == Axis::Attribute)?;
                let predicates = self.parse_predicates()?;
                return Ok(Step {
                    axis,
                    test,
                    predicates,
                expr: None,});
            }
        }
        let test = self.parse_node_test(false)?;
        let predicates = self.parse_predicates()?;
        Ok(Step {
            axis: Axis::Child,
            test,
            predicates,
        expr: None,})
    }

    fn parse_predicates(&mut self) -> Result<Vec<Expr>, String> {
        let mut preds = Vec::new();
        while self.eat_tok(&Tok::LBracket)? {
            let e = self.parse_expr()?;
            self.expect_tok(&Tok::RBracket)?;
            preds.push(e);
        }
        Ok(preds)
    }

    fn parse_node_test(&mut self, attr_axis: bool) -> Result<NodeTest, String> {
        let t = self.peek()?;
        match &t.kind {
            Tok::Star => {
                self.advance()?;
                if self.at(&Tok::Colon)? {
                    let t2 = self.peek_ahead(1)?;
                    if let Tok::Name(local) = t2.kind {
                        self.advance()?;
                        self.advance()?;
                        return Ok(NodeTest::Name(NameTest::AnyPrefixLocal(local)));
                    }
                }
                Ok(NodeTest::Name(NameTest::Wildcard))
            }
            Tok::Name(name) => {
                let t1 = self.peek_ahead(1)?;
                if t1.kind == Tok::LParen {
                    if let Some(test) = self.parse_kind_test(name)? {
                        return Ok(test);
                    }
                }
                if t1.kind == Tok::Colon {
                    let t2 = self.peek_ahead(2)?;
                    if t2.kind == Tok::Star {
                        self.advance()?;
                        self.advance()?;
                        self.advance()?;
                        let uri = self.resolve_prefix_uri(name)?;
                        return Ok(NodeTest::Name(NameTest::NamespaceWildcard(uri)));
                    }
                    if let Tok::Name(local) = t2.kind {
                        let t3 = self.peek_ahead(3)?;
                        if t3.kind == Tok::LParen {
                            return Err(format!(
                                "node test `{}:{}()` is not supported",
                                name, local
                            ));
                        }
                        self.advance()?;
                        self.advance()?;
                        self.advance()?;
                        let resolved = self.resolve_name_test(Some(name), &local, attr_axis)?;
                        return Ok(NodeTest::Name(NameTest::QName(resolved)));
                    }
                }
                self.advance()?;
                let resolved = self.resolve_name_test(None, name, attr_axis)?;
                Ok(NodeTest::Name(NameTest::QName(resolved)))
            }
            _ => Err(format!(
                "expected a node test but found {} at offset {}",
                t.kind.describe(),
                t.start
            )),
        }
    }

    fn parse_kind_test(&mut self, name: &str) -> Result<Option<NodeTest>, String> {
        let kind = match name {
            "node" => Some("node"),
            "text" => Some("text"),
            "comment" => Some("comment"),
            "processing-instruction" => Some("pi"),
            "element" => Some("element"),
            "attribute" => Some("attribute"),
            "document-node" => Some("document"),
            "schema-element" => Some("element"),
            "schema-attribute" => Some("attribute"),
            "namespace-node" => Some("node"),
            _ => None,
        };
        let Some(kind) = kind else {
            return Ok(None);
        };
        self.advance()?; // kind test name
        self.expect_tok(&Tok::LParen)?;
        let test = match kind {
            "node" => {
                // optional nested node test is accepted and ignored
                if !self.at(&Tok::RParen)? {
                    let _ = self.parse_node_test(false)?;
                }
                NodeTest::AnyNode
            }
            "text" => NodeTest::Text,
            "comment" => NodeTest::Comment,
            "pi" => {
                let target = match self.peek()?.kind {
                    Tok::String(s) => {
                        self.advance()?;
                        Some(s)
                    }
                    Tok::Name(n) => {
                        self.advance()?;
                        Some(n)
                    }
                    _ => None,
                };
                NodeTest::ProcessingInstruction(target)
            }
            "element" | "attribute" => {
                let mut nm = None;
                if !self.at(&Tok::RParen)? {
                    if let Tok::Name(_) = self.peek()?.kind {
                        let q = self.parse_qname()?;
                        let attribute = kind == "attribute";
                        let resolved = match q.split_once(':') {
                            Some((prefix, local)) => {
                                self.resolve_name_test(Some(prefix), local, attribute)?
                            }
                            None => self.resolve_name_test(None, &q, attribute)?,
                        };
                        nm = Some(resolved);
                    } else if self.at(&Tok::Star)? {
                        self.advance()?;
                        if self.eat_tok(&Tok::Colon)? {
                            if let Tok::Name(_) = self.peek()?.kind {
                                let _ = self.advance()?;
                            }
                        }
                    }
                    // optional type annotation: `, xs:string`
                    if self.eat_tok(&Tok::Comma)? {
                        while !self.at(&Tok::RParen)? && self.peek()?.kind != Tok::Eof {
                            self.advance()?;
                        }
                    }
                }
                if kind == "attribute" {
                    NodeTest::Attribute(nm)
                } else {
                    NodeTest::Element(nm)
                }
            }
            "document" => {
                if !self.at(&Tok::RParen)? {
                    // document-node(element(...))
                    while !self.at(&Tok::RParen)? && self.peek()?.kind != Tok::Eof {
                        self.advance()?;
                    }
                }
                NodeTest::Document
            }
            _ => NodeTest::AnyNode,
        };
        self.expect_tok(&Tok::RParen)?;
        Ok(Some(test))
    }

    // -----------------------------------------------------------------
    // Postfix and primary expressions
    // -----------------------------------------------------------------

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            let t = self.peek()?;
            match t.kind {
                Tok::LBracket => {
                    let mut predicates = Vec::new();
                    while self.eat_tok(&Tok::LBracket)? {
                        predicates.push(self.parse_expr()?);
                        self.expect_tok(&Tok::RBracket)?;
                    }
                    expr = Expr::Filter {
                        base: Box::new(expr),
                        predicates,
                    };
                }
                Tok::LParen => {
                    let args = self.parse_args()?;
                    expr = Expr::DynamicCall {
                        base: Box::new(expr),
                        args,
                    };
                }
                Tok::Question => {
                    self.advance()?;
                    let key = self.parse_lookup_key()?;
                    expr = Expr::Lookup {
                        base: Box::new(expr),
                        key,
                    };
                }
                Tok::Dot => {
                    // Xidel dot notation: expr.name (only directly adjacent).
                    let t1 = self.peek_ahead(1)?;
                    if matches!(&t1.kind, Tok::Name(_)) && t1.start == t.end {
                        if !self.options.allow_dot_notation {
                            return Err("dot notation is disabled in this query mode".into());
                        }
                        self.advance()?;
                        let name = self.parse_name()?;
                        expr = Expr::Lookup {
                            base: Box::new(expr),
                            key: LookupKey::Name(name),
                        };
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_lookup_key(&mut self) -> Result<LookupKey, String> {
        let t = self.peek()?;
        match t.kind {
            Tok::Star => {
                self.advance()?;
                Ok(LookupKey::Wildcard)
            }
            Tok::Name(n) => {
                self.advance()?;
                Ok(LookupKey::Name(n))
            }
            Tok::Number(ref n) => {
                if let Ok(i) = n.parse::<i64>() {
                    self.advance()?;
                    Ok(LookupKey::Integer(i))
                } else {
                    Err("only integer lookup keys are supported".into())
                }
            }
            Tok::LParen => {
                self.advance()?;
                let e = self.parse_expr()?;
                self.expect_tok(&Tok::RParen)?;
                Ok(LookupKey::Key(Box::new(e)))
            }
            _ => Err(format!(
                "expected a lookup key after `?` but found {}",
                t.kind.describe()
            )),
        }
    }

    fn parse_args(&mut self) -> Result<Vec<Expr>, String> {
        self.expect_tok(&Tok::LParen)?;
        let mut args = Vec::new();
        if self.eat_tok(&Tok::RParen)? {
            return Ok(args);
        }
        loop {
            args.push(self.parse_expr_single()?);
            if self.eat_tok(&Tok::Comma)? {
                continue;
            }
            break;
        }
        self.expect_tok(&Tok::RParen)?;
        Ok(args)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        let t = self.peek()?;
        match &t.kind {
            Tok::Number(n) => {
                let n = n.clone();
                self.advance()?;
                if !n.contains('.') && !n.contains('e') && !n.contains('E') {
                    if let Ok(i) = n.parse::<i64>() {
                        return Ok(Expr::Literal(Item::Int(i)));
                    }
                }
                if !n.contains('e') && !n.contains('E') {
                    if let Some(decimal) = crate::value::decimal_from_lexical(&n) {
                        return Ok(Expr::Literal(decimal));
                    }
                }
                let f = n.parse::<f64>().map_err(|_| format!("invalid number `{}`", n))?;
                Ok(Expr::Literal(Item::Float(f)))
            }
            Tok::String(s) => {
                let s = s.clone();
                self.advance()?;
                Ok(Expr::Literal(Item::String(s)))
            }
            Tok::ExtString(s) => {
                if !self.options.allow_extended_strings {
                    return Err("extended string literals are disabled in this query mode".into());
                }
                let s = s.clone();
                self.advance()?;
                self.parse_ext_string(&s)
            }
            Tok::Dollar => {
                self.advance()?;
                let name = self.parse_var_name()?;
                Ok(Expr::Var(name))
            }
            Tok::Dot => {
                let dot_end = t.end;
                self.advance()?;
                let t1 = self.peek()?;
                if let Tok::Name(n) = &t1.kind {
                    if t1.start == dot_end {
                        if !self.options.allow_dot_notation {
                            return Err("dot notation is disabled in this query mode".into());
                        }
                        let n = n.clone();
                        self.advance()?;
                        return Ok(Expr::Lookup {
                            base: Box::new(Expr::ContextItem),
                            key: LookupKey::Name(n),
                        });
                    }
                }
                Ok(Expr::ContextItem)
            }
            Tok::LParen => {
                self.advance()?;
                if self.eat_tok(&Tok::RParen)? {
                    return Ok(Expr::Empty);
                }
                let e = self.parse_expr()?;
                self.expect_tok(&Tok::RParen)?;
                Ok(e)
            }
            Tok::LBracket => {
                if !self.options.allow_arrays {
                    return Err("array literals are disabled in this XQuery version/mode".into());
                }
                self.advance()?;
                let mut members = Vec::new();
                if self.eat_tok(&Tok::RBracket)? {
                    return Ok(Expr::Array(members));
                }
                loop {
                    members.push(self.parse_expr_single()?);
                    if self.eat_tok(&Tok::Comma)? {
                        if self.at(&Tok::RBracket)? {
                            break;
                        }
                        continue;
                    }
                    break;
                }
                self.expect_tok(&Tok::RBracket)?;
                Ok(Expr::Array(members))
            }
            Tok::LBrace => {
                if !self.options.allow_json_objects {
                    return Err("JSON object literals are disabled in this query mode".into());
                }
                self.advance()?;
                let mut entries = Vec::new();
                if self.eat_tok(&Tok::RBrace)? {
                    return Ok(Expr::Object(entries));
                }
                loop {
                    let key = self.parse_expr_single()?;
                    self.expect_tok(&Tok::Colon)?;
                    let value = self.parse_expr_single()?;
                    entries.push((key, value));
                    if self.eat_tok(&Tok::Comma)? {
                        if self.at(&Tok::RBrace)? {
                            break;
                        }
                        continue;
                    }
                    break;
                }
                self.expect_tok(&Tok::RBrace)?;
                Ok(Expr::Object(entries))
            }
            Tok::Lt => {
                // Direct element constructor.
                let start = t.start;
                let (mut ctor, used) = parse_direct_element(
                    &self.src[start..],
                    self.options,
                    &self.namespaces,
                    self.default_element_namespace.as_deref(),
                )?;
                self.pos = start + used;
                self.apply_boundary_space(&mut ctor);
                self.resolve_constructor_names(&mut ctor)?;
                Ok(Expr::Constructor(ctor))
            }
            Tok::Name(name) => {
                let name = name.clone();
                let t1 = self.peek_ahead(1)?;
                if name == "function" && t1.kind == Tok::LParen {
                    self.advance()?;
                    let params = self.parse_param_list()?;
                    if self.eat_name("as")? {
                        let _ = self.skip_type_until(&[], &[Tok::LBrace])?;
                    }
                    self.expect_tok(&Tok::LBrace)?;
                    let body = self.parse_expr()?;
                    self.expect_tok(&Tok::RBrace)?;
                    return Ok(Expr::Closure {
                        params,
                        body: Box::new(body),
                    });
                }
                if name == "map" && t1.kind == Tok::LBrace {
                    if !self.options.allow_maps {
                        return Err("map constructors are disabled in this XQuery version/mode".into());
                    }
                    self.advance()?;
                    self.advance()?;
                    let entries = self.parse_map_entries()?;
                    return Ok(Expr::MapCtor(entries));
                }
                if name == "array" && t1.kind == Tok::LBrace {
                    if !self.options.allow_arrays {
                        return Err("array constructors are disabled in this XQuery version/mode".into());
                    }
                    self.advance()?;
                    self.advance()?;
                    if self.eat_tok(&Tok::RBrace)? {
                        return Ok(Expr::ArrayCtor(Box::new(Expr::Empty)));
                    }
                    let e = self.parse_expr()?;
                    self.expect_tok(&Tok::RBrace)?;
                    return Ok(Expr::ArrayCtor(Box::new(e)));
                }
                if matches!(name.as_str(), "element" | "attribute") && t1.kind != Tok::LParen {
                    return self.parse_computed_element_or_attribute(&name);
                }
                if matches!(name.as_str(), "text" | "comment" | "document") && t1.kind == Tok::LBrace {
                    self.advance()?;
                    self.expect_tok(&Tok::LBrace)?;
                    let body = self.parse_expr()?;
                    self.expect_tok(&Tok::RBrace)?;
                    let n = match name.as_str() {
                        "text" => NodeCtor::Text(Box::new(body)),
                        "comment" => NodeCtor::Comment(Box::new(body)),
                        _ => NodeCtor::Document(Box::new(body)),
                    };
                    return Ok(Expr::Constructor(n));
                }
                if name == "processing-instruction" && t1.kind != Tok::LParen {
                    return self.parse_computed_pi();
                }
                if self.options.allow_json_literals
                    && matches!(name.as_str(), "true" | "false" | "null")
                    && t1.kind != Tok::LParen
                    && t1.kind != Tok::Hash
                {
                    self.advance()?;
                    let item = match name.as_str() {
                        "true" => Item::Bool(true),
                        "false" => Item::Bool(false),
                        _ => Item::Null,
                    };
                    return Ok(Expr::Literal(item));
                }
                // Function call, named function reference or QName function call.
                let qname = self.parse_qname()?;
                let t2 = self.peek()?;
                if t2.kind == Tok::Hash {
                    let arity = self.parse_arity()?;
                    return Ok(Expr::NamedFunctionRef {
                        name: qname,
                        arity,
                    });
                }
                if t2.kind == Tok::LParen {
                    let args = self.parse_args()?;
                    return Ok(Expr::FunctionCall { name: qname, args });
                }
                Err(format!(
                    "unexpected name `{}` at offset {} in expression (expected a path step or function call)",
                    qname, t.start
                ))
            }
            _ => Err(format!(
                "unexpected {} at offset {} in expression",
                t.kind.describe(),
                t.start
            )),
        }
    }

    fn parse_map_entries(&mut self) -> Result<Vec<(Expr, Expr)>, String> {
        let mut entries = Vec::new();
        if self.eat_tok(&Tok::RBrace)? {
            return Ok(entries);
        }
        loop {
            let key = self.parse_expr_single()?;
            self.expect_tok(&Tok::Colon)?;
            let value = self.parse_expr_single()?;
            entries.push((key, value));
            if self.eat_tok(&Tok::Comma)? {
                if self.at(&Tok::RBrace)? {
                    break;
                }
                continue;
            }
            break;
        }
        self.expect_tok(&Tok::RBrace)?;
        Ok(entries)
    }

    fn parse_arity(&mut self) -> Result<usize, String> {
        self.expect_tok(&Tok::Hash)?;
        let t = self.advance()?;
        match t.kind {
            Tok::Number(n) => n
                .parse::<usize>()
                .map_err(|_| format!("invalid function arity `{}`", n)),
            _ => Err("expected an integer arity after `#`".into()),
        }
    }

    fn parse_computed_element_or_attribute(&mut self, kind: &str) -> Result<Expr, String> {
        self.advance()?; // keyword
        let mut static_name = None;
        let mut name_expr = None;
        if self.eat_tok(&Tok::LBrace)? {
            let e = self.parse_expr()?;
            self.expect_tok(&Tok::RBrace)?;
            name_expr = Some(Box::new(e));
        } else {
            let n = self.parse_qname()?;
            static_name = Some(n);
        }
        self.expect_tok(&Tok::LBrace)?;
        let body = self.parse_expr()?;
        self.expect_tok(&Tok::RBrace)?;
        let ctor = if kind == "element" {
            NodeCtor::ComputedElement {
                name: name_expr,
                name_static: static_name,
                body: Box::new(body),
            }
        } else {
            let name = if let Some(e) = name_expr {
                e
            } else {
                Box::new(Expr::string(static_name.unwrap_or_default()))
            };
            NodeCtor::ComputedAttribute {
                name,
                value: Box::new(body),
            }
        };
        let mut ctor = ctor;
        self.resolve_constructor_names(&mut ctor)?;
        Ok(Expr::Constructor(ctor))
    }

    fn parse_computed_pi(&mut self) -> Result<Expr, String> {
        self.advance()?;
        let mut target = None;
        let mut target_expr = None;
        if self.eat_tok(&Tok::LBrace)? {
            let e = self.parse_expr()?;
            self.expect_tok(&Tok::RBrace)?;
            target_expr = Some(Box::new(e));
        } else if let Tok::Name(n) = self.peek()?.kind {
            self.advance()?;
            target = Some(n);
        }
        self.expect_tok(&Tok::LBrace)?;
        let value = self.parse_expr()?;
        self.expect_tok(&Tok::RBrace)?;
        Ok(Expr::Constructor(NodeCtor::ProcessingInstruction {
            target,
            target_expr,
            value: Box::new(value),
        }))
    }

    fn parse_ext_string(&self, content: &str) -> Result<Expr, String> {
        let parts = parse_ctor_string_parts(
            content,
            self.options,
            &self.namespaces,
            self.default_element_namespace.as_deref(),
        )?;
        Ok(Expr::StringCtor(parts))
    }
}

fn literal_lookup_key(expr: &Expr) -> Option<LookupKey> {
    match expr {
        Expr::Literal(Item::String(s)) => Some(LookupKey::Name(s.clone())),
        Expr::Literal(Item::Int(i)) => Some(LookupKey::Integer(*i)),
        _ => None,
    }
}

fn is_kind_test_name(name: &str) -> bool {
    matches!(
        name,
        "node"
            | "text"
            | "comment"
            | "processing-instruction"
            | "element"
            | "attribute"
            | "document-node"
            | "schema-element"
            | "schema-attribute"
            | "namespace-node"
    )
}

/// Parse `{...}` style string content containing enclosed expressions, as used
/// by extended strings `x"..."`.  Also used for direct attribute values where
/// static text parts can contain entity escapes.
fn parse_ctor_string_parts(
    content: &str,
    options: ParseOptions,
    namespaces: &HashMap<String, String>,
    default_element_namespace: Option<&str>,
) -> Result<Vec<CtorPart>, String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let bytes = content.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = content[i..].chars().next().unwrap();
        match ch {
            '{' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    cur.push('{');
                    i += 2;
                } else {
                    let end = find_matching_brace(content, i)?;
                    if !cur.is_empty() {
                        parts.push(CtorPart::Text(std::mem::take(&mut cur)));
                    }
                    let inner = &content[i + 1..end];
                    let expr = parse_expr_source_with_context(
                        inner,
                        options,
                        namespaces,
                        default_element_namespace,
                    )?;
                    parts.push(CtorPart::Expr(expr));
                    i = end + 1;
                }
            }
            '}' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                    cur.push('}');
                    i += 2;
                } else {
                    return Err("unbalanced `}` in extended string".into());
                }
            }
            '&' => {
                if let Some(semi) = content[i..].find(';') {
                    let name = &content[i + 1..i + semi];
                    if !name.is_empty() && name.len() < 40 && !name.contains(char::is_whitespace) {
                        if let Some(c) = resolve_entity(name) {
                            cur.push(c);
                            i += semi + 1;
                            continue;
                        } else {
                            cur.push('&');
                            i += 1;
                            continue;
                        }
                    }
                }
                cur.push('&');
                i += 1;
            }
            _ => {
                cur.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    if !cur.is_empty() {
        parts.push(CtorPart::Text(cur));
    }
    Ok(parts)
}

// ---------------------------------------------------------------------------
// Direct XML element constructors
// ---------------------------------------------------------------------------

pub fn parse_direct_element(
    s: &str,
    options: ParseOptions,
    namespaces: &HashMap<String, String>,
    default_element_namespace: Option<&str>,
) -> Result<(NodeCtor, usize), String> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'<') {
        return Err("expected `<`".into());
    }
    let mut i = 1usize;
    let (name, ni) = read_xml_name(s, i)?;
    if name.is_empty() {
        return Err("expected an element name after `<`".into());
    }
    i = ni;
    let mut attrs = Vec::new();
    loop {
        i = skip_ws(s, i);
        if s[i..].starts_with("/>") {
            i += 2;
            return Ok((
                NodeCtor::Element {
                    name,
                    attrs,
                    children: Vec::new(),
                },
                i,
            ));
        }
        if bytes.get(i) == Some(&b'>') {
            i += 1;
            break;
        }
        if i >= bytes.len() {
            return Err(format!("unterminated start tag `<{}>`", name));
        }
        let (aname, ni) = read_xml_name(s, i)?;
        if aname.is_empty() {
            return Err(format!(
                "expected an attribute name in `<{}>` at offset {}",
                name, i
            ));
        }
        i = skip_ws(s, ni);
        if bytes.get(i) != Some(&b'=') {
            return Err(format!("expected `=` after attribute `{}`", aname));
        }
        i += 1;
        i = skip_ws(s, i);
        let quote = match bytes.get(i) {
            Some(b'"') => '"',
            Some(b'\'') => '\'',
            _ => return Err(format!("expected a quoted value for attribute `{}`", aname)),
        };
        i += 1;
        let (value, ni) = parse_direct_attr_value(
            s,
            i,
            quote,
            options,
            namespaces,
            default_element_namespace,
        )?;
        i = ni;
        attrs.push(AttrCtor {
            name: aname,
            value,
        });
    }
    // Content.
    let mut children: Vec<Expr> = Vec::new();
    let mut text = String::new();
    let flush = |text: &mut String, children: &mut Vec<Expr>| {
        if !text.is_empty() {
            children.push(Expr::Literal(Item::String(std::mem::take(text))));
        }
    };
    loop {
        if i >= bytes.len() {
            return Err(format!("unterminated element `<{}>`", name));
        }
        if s[i..].starts_with("</") {
            flush(&mut text, &mut children);
            let (end_name, ni) = read_xml_name(s, i + 2)?;
            let j = skip_ws(s, ni);
            if bytes.get(j) != Some(&b'>') {
                return Err(format!("expected `>` in closing tag `</{}>`", end_name));
            }
            if end_name != name {
                return Err(format!(
                    "mismatched closing tag `</{}>` for `<{}>`",
                    end_name, name
                ));
            }
            i = j + 1;
            return Ok((
                NodeCtor::Element {
                    name,
                    attrs,
                    children,
                },
                i,
            ));
        }
        if s[i..].starts_with("<!--") {
            if let Some(end) = s[i + 4..].find("-->") {
                i += 4 + end + 3;
                continue;
            }
            return Err("unterminated XML comment in constructor".into());
        }
        if s[i..].starts_with("<![CDATA[") {
            if let Some(end) = s[i + 9..].find("]]>") {
                text.push_str(&s[i + 9..i + 9 + end]);
                i += 9 + end + 3;
                continue;
            }
            return Err("unterminated CDATA section in constructor".into());
        }
        if s[i..].starts_with("<?") {
            if let Some(end) = s[i + 2..].find("?>") {
                i += 2 + end + 2;
                continue;
            }
            return Err("unterminated processing instruction in constructor".into());
        }
        if bytes[i] == b'<' {
            flush(&mut text, &mut children);
            let (child, used) = parse_direct_element(
                &s[i..],
                options,
                namespaces,
                default_element_namespace,
            )?;
            children.push(Expr::Constructor(child));
            i += used;
        } else if bytes[i] == b'{' {
            if bytes.get(i + 1) == Some(&b'{') {
                text.push('{');
                i += 2;
            } else {
                flush(&mut text, &mut children);
                let end = find_matching_brace(s, i)?;
                let inner = &s[i + 1..end];
                let expr = parse_expr_source_with_context(
                    inner,
                    options,
                    namespaces,
                    default_element_namespace,
                )?;
                children.push(expr);
                i = end + 1;
            }
        } else if bytes[i] == b'}' {
            if bytes.get(i + 1) == Some(&b'}') {
                text.push('}');
                i += 2;
            } else {
                return Err("unexpected `}` in element constructor content".into());
            }
        } else if bytes[i] == b'&' {
            if let Some(semi) = s[i..].find(';') {
                let ent = &s[i + 1..i + semi];
                if !ent.is_empty() && ent.len() < 40 && !ent.contains(char::is_whitespace) {
                    if let Some(c) = resolve_entity(ent) {
                        text.push(c);
                        i += semi + 1;
                        continue;
                    }
                }
            }
            text.push('&');
            i += 1;
        } else {
            let ch = s[i..].chars().next().unwrap();
            text.push(ch);
            i += ch.len_utf8();
        }
    }
}

fn parse_direct_attr_value(
    s: &str,
    mut i: usize,
    quote: char,
    options: ParseOptions,
    namespaces: &HashMap<String, String>,
    default_element_namespace: Option<&str>,
) -> Result<(Expr, usize), String> {
    let bytes = s.as_bytes();
    let mut parts: Vec<CtorPart> = Vec::new();
    let mut cur = String::new();
    loop {
        if i >= bytes.len() {
            return Err("unterminated attribute value".into());
        }
        let ch = s[i..].chars().next().unwrap();
        if ch == quote {
            i += 1;
            break;
        }
        if ch == '{' {
            if bytes.get(i + 1) == Some(&b'{') {
                cur.push('{');
                i += 2;
                continue;
            }
            if !cur.is_empty() {
                parts.push(CtorPart::Text(std::mem::take(&mut cur)));
            }
            let end = find_matching_brace(s, i)?;
            let inner = &s[i + 1..end];
            parts.push(CtorPart::Expr(parse_expr_source_with_context(
                inner,
                options,
                namespaces,
                default_element_namespace,
            )?));
            i = end + 1;
        } else if ch == '}' {
            if bytes.get(i + 1) == Some(&b'}') {
                cur.push('}');
                i += 2;
            } else {
                return Err("unbalanced `}` in attribute value".into());
            }
        } else if ch == '&' {
            if let Some(semi) = s[i..].find(';') {
                let ent = &s[i + 1..i + semi];
                if !ent.is_empty() && !ent.contains(char::is_whitespace) {
                    if let Some(c) = resolve_entity(ent) {
                        cur.push(c);
                        i += semi + 1;
                        continue;
                    }
                }
            }
            cur.push('&');
            i += 1;
        } else {
            // XML attribute-value normalization: tab/newline become space.
            if ch == '\n' || ch == '\r' || ch == '\t' {
                cur.push(' ');
            } else {
                cur.push(ch);
            }
            i += ch.len_utf8();
        }
    }
    if parts.is_empty() {
        Ok((Expr::Literal(Item::String(cur)), i))
    } else {
        if !cur.is_empty() {
            parts.push(CtorPart::Text(cur));
        }
        Ok((Expr::StringCtor(parts), i))
    }
}

fn skip_ws(s: &str, mut i: usize) -> usize {
    let bytes = s.as_bytes();
    while i < bytes.len() && (bytes[i] as char).is_whitespace() {
        i += 1;
    }
    i
}

fn read_xml_name(s: &str, mut i: usize) -> Result<(String, usize), String> {
    let bytes = s.as_bytes();
    let start = i;
    while i < bytes.len() {
        let ch = s[i..].chars().next().unwrap();
        let ok = if i == start {
            ch == '_' || ch == ':' || ch.is_alphabetic()
        } else {
            ch == '_' || ch == ':' || ch == '-' || ch == '.' || ch.is_alphanumeric()
        };
        if !ok {
            break;
        }
        i += ch.len_utf8();
    }
    Ok((s[start..i].to_string(), i))
}
