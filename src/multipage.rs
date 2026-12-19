//! Multipage action templates (`--extract-kind=multipage`, `--template-file`).

use std::path::Path;
use std::sync::Arc;

use crate::dom::{parse_html_fragment, parse_xml_document, InputFormat, NodeRef};
use crate::pattern::{parse_pattern, run_pattern, PatEvent};
use crate::runtime::Runtime;
use crate::value::{atomize, object_get, Item, Sequence};
use crate::xpath::eval::{EvalCtx, XError};
use crate::xpath::lexer::find_matching_brace;
use crate::xpath::parser::{parse_expr_source, parse_query};

#[derive(Clone, Debug)]
pub struct Action {
    pub id: Option<String>,
    pub node: NodeRef,
}

#[derive(Clone)]
pub struct Template {
    pub doc: NodeRef,
    pub actions: Vec<Action>,
    pub base_dir: Option<String>,
}

fn bare_ampersand_source(source: &str) -> String {
    fn valid_entity(rest: &str) -> bool {
        let Some(end) = rest.find(';') else {
            return false;
        };
        let name = &rest[..end];
        if name.is_empty() {
            return false;
        }
        if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
            return !hex.is_empty() && hex.chars().all(|ch| ch.is_ascii_hexdigit());
        }
        if let Some(decimal) = name.strip_prefix('#') {
            return !decimal.is_empty() && decimal.chars().all(|ch| ch.is_ascii_digit());
        }
        name.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    }

    let mut out = String::with_capacity(source.len());
    let mut index = 0usize;
    while index < source.len() {
        let rest = &source[index..];
        if rest.starts_with("<![CDATA[") {
            if let Some(end) = rest.find("]]>") {
                let take = end + 3;
                out.push_str(&rest[..take]);
                index += take;
                continue;
            }
        }
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                let take = end + 3;
                out.push_str(&rest[..take]);
                index += take;
                continue;
            }
        }
        let ch = rest.chars().next().unwrap();
        if ch == '&' && !valid_entity(&rest[1..]) {
            out.push_str("&amp;");
        } else {
            out.push(ch);
        }
        index += ch.len_utf8();
    }
    out
}

fn parse_document_lenient(source: &str) -> Result<Arc<crate::dom::Document>, String> {
    match parse_xml_document(source, None, InputFormat::Xml) {
        Ok(doc) => Ok(doc),
        Err(error) if error.is_security_error() => Err(error.to_string()),
        Err(_) => match parse_xml_document(
            &bare_ampersand_source(source),
            None,
            InputFormat::Xml,
        ) {
            Ok(doc) => Ok(doc),
            Err(error) if error.is_security_error() => Err(error.to_string()),
            Err(_) => Ok(parse_html_fragment(source, None, InputFormat::Xml)),
        },
    }
}

pub fn parse_template(source: &str, base_dir: Option<String>) -> Result<Arc<Template>, String> {
    if source.len() > crate::dom::MAX_XML_INPUT_BYTES {
        return Err(format!(
            "resource limit exceeded: multipage template exceeds {} bytes",
            crate::dom::MAX_XML_INPUT_BYTES
        ));
    }
    let doc = parse_document_lenient(source)?;
    let doc_node = NodeRef::document(doc);
    let root = doc_node
        .children()
        .into_iter()
        .find(|c| c.is_element())
        .ok_or_else(|| "multipage template has no root element".to_string())?;
    let local = root.local_name().to_ascii_lowercase();
    let mut actions = Vec::new();
    if local == "actions" {
        for child in root.children() {
            if child.is_element() && child.local_name().eq_ignore_ascii_case("action") {
                actions.push(Action {
                    id: child.attr_ci("id").map(|s| s.to_string()),
                    node: child,
                });
            }
        }
    } else if local == "action" {
        actions.push(Action {
            id: root.attr_ci("id").map(|s| s.to_string()),
            node: root,
        });
    } else {
        // A template file that directly contains action children or patterns.
        for child in root.children() {
            if child.is_element() && child.local_name().eq_ignore_ascii_case("action") {
                actions.push(Action {
                    id: child.attr_ci("id").map(|s| s.to_string()),
                    node: child,
                });
            }
        }
        if actions.is_empty() {
            return Err(format!(
                "multipage template root must be <action> or <actions>, found <{}>",
                local
            ));
        }
    }
    Ok(Arc::new(Template {
        doc: doc_node,
        actions,
        base_dir,
    }))
}

fn find_action<'a>(template: &'a Template, name: &str) -> Option<&'a Action> {
    let wanted = name.trim().trim_end_matches('?');
    template
        .actions
        .iter()
        .find(|a| a.id.as_deref() == Some(wanted))
}

fn action_id_matches(action_name: Option<&str>) -> &str {
    action_name.unwrap_or("")
}

/// Execute the selected action(s) of a template.
pub fn execute_selected(
    rt: &mut Runtime,
    template: &Arc<Template>,
    selected: Option<&str>,
    ctx: &EvalCtx,
) -> Result<Vec<PatEvent>, String> {
    let mut runner = Runner {
        rt,
        template,
        emit_assignments: false,
        events: Vec::new(),
        depth: 0,
    };
    let mut current: Option<crate::runtime::Page> = None;
    if let Some(sel) = selected {
        let names: Vec<String> = sel
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if names.is_empty() {
            if let Some(a) = template.actions.first() {
                runner.run_action(a, ctx, &mut current)?;
            }
        } else {
            for name in names {
                if name.ends_with('?') {
                    if let Some(a) = find_action(template, &name) {
                        runner.run_action(a, ctx, &mut current)?;
                    }
                } else if let Some(a) = find_action(template, &name) {
                    runner.run_action(a, ctx, &mut current)?;
                } else {
                    return Err(format!("multipage action `{}` not found", name));
                }
            }
        }
    } else if let Some(a) = template.actions.first() {
        runner.run_action(a, ctx, &mut current)?;
    }
    Ok(runner.events)
}

pub fn x_call_action(rt: &mut Runtime, args: &[Sequence], ctx: &EvalCtx) -> Result<Sequence, XError> {
    let name = args
        .first()
        .and_then(|s| s.first())
        .map(|i| i.string_value())
        .unwrap_or_default();
    let Some(template) = rt.current_template.clone() else {
        if name.ends_with('?') {
            return Ok(Vec::new());
        }
        return Err(XError::new("XPTY0004", "x:call-action: no multipage template is active"));
    };
    let Some(action) = find_action(&template, &name).cloned() else {
        if name.ends_with('?') {
            return Ok(Vec::new());
        }
        return Err(XError::new(
            "XPTY0004",
            format!("x:call-action: action `{}` not found", name),
        ));
    };
    let mut runner = Runner {
        rt,
        template: &template,
        emit_assignments: true,
        events: Vec::new(),
        depth: 0,
    };
    let mut current: Option<crate::runtime::Page> = None;
    runner
        .run_action(&action, ctx, &mut current)
        .map_err(|e| XError::new("FOER0000", e))?;
    // Return values produced by the action (rare); variable assignments were
    // already logged into the runtime and will be printed with the extract.
    let values = runner
        .events
        .into_iter()
        .filter_map(|ev| match ev {
            PatEvent::Value(it) => Some(it),
            _ => None,
        })
        .collect();
    Ok(values)
}

pub fn x_has_action(rt: &Runtime, args: &[Sequence]) -> Sequence {
    let name = args
        .first()
        .and_then(|s| s.first())
        .map(|i| i.string_value())
        .unwrap_or_default();
    let exists = rt
        .current_template
        .as_ref()
        .map(|t| find_action(t, &name).is_some())
        .unwrap_or(false);
    vec![Item::Bool(exists)]
}

struct Runner<'a> {
    rt: &'a mut Runtime,
    template: &'a Template,
    emit_assignments: bool,
    events: Vec<PatEvent>,
    depth: usize,
}

fn error_code_from_message(msg: &str) -> String {
    if let Some(pos) = msg.find("HTTP error ") {
        let digits: String = msg[pos + 11..].chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return format!("http{}", digits);
        }
    }
    if let Some(pos) = msg.find("code `") {
        let rest = &msg[pos + 6..];
        if let Some(end) = rest.find('`') {
            return rest[..end].to_string();
        }
    }
    let bytes = msg.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i].is_ascii_digit()) {
                i += 1;
            }
            let token = &msg[start..i];
            if token.len() >= 4 && token.chars().rev().take(4).all(|c| c.is_ascii_digit()) {
                return token.to_string();
            }
        } else {
            i += 1;
        }
    }
    String::new()
}

fn http_code_pattern_matches(pattern: &str, code: &str) -> bool {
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

fn rule_matches(rule: &str, code: &str) -> bool {
    if rule == "*" || rule == "*:*" {
        return true;
    }
    if code.starts_with("http") {
        let digits = code.strip_prefix("http").unwrap_or(code);
        if rule == "http" {
            return true;
        }
        if let Some(pattern) = rule.strip_prefix("http:") {
            return http_code_pattern_matches(pattern, digits);
        }
        if let Some(pattern) = rule.strip_prefix("http") {
            if pattern.is_empty() {
                return true;
            }
            if http_code_pattern_matches(pattern, digits) || rule == code {
                return true;
            }
        }
        // HTTP failures belong to the PXP/template namespace.  In
        // particular `err:*` must not consume an HTTP status before a later
        // `pxp:*` catch can handle it.
        if let Some((prefix, local)) = rule.split_once(':') {
            if prefix == "pxp" {
                return local == "*" || local == digits || local == code;
            }
        }
        return false;
    }
    if let Some((prefix, local)) = rule.split_once(':') {
        if local == "*" {
            return prefix == "err";
        }
        return (prefix == "err" || prefix == "*") && local == code;
    }
    false
}

fn catch_matches(errors: Option<&str>, code: &str) -> bool {
    match errors {
        None => true,
        Some(list) => list.split_whitespace().any(|rule| rule_matches(rule, code)),
    }
}

fn whole_brace_expression(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') || trimmed.starts_with("{{") {
        return None;
    }
    let end = find_matching_brace(trimmed, 0).ok()?;
    if end + 1 != trimmed.len() {
        return None;
    }
    Some(trimmed[1..end].trim())
}

fn resolve_asset(path: &str, base_dir: Option<&str>) -> String {
    if Path::new(path).exists() {
        return path.to_string();
    }
    if let Some(b) = base_dir {
        let p = Path::new(b).join(path);
        if p.exists() {
            return p.to_string_lossy().to_string();
        }
    }
    path.to_string()
}

impl<'a> Runner<'a> {
    fn base_dir(&self) -> Option<&str> {
        self.template.base_dir.as_deref()
    }

    fn resolve_page_url(&self, url: &str, current: &Option<crate::runtime::Page>) -> String {
        if url.starts_with("http://")
            || url.starts_with("https://")
            || url.starts_with("file://")
            || Path::new(url).exists()
        {
            return url.to_string();
        }
        if let Some(b) = self.base_dir() {
            let p = Path::new(b).join(url);
            if p.exists() {
                return p.to_string_lossy().to_string();
            }
        }
        // Relative page references in loops/templates are resolved against
        // the previously loaded page (a page rendered from tests/a.xml can
        // point to "b.xml" meaning tests/b.xml).
        if let Some(prev) = current {
            if !prev.url.is_empty() {
                let resolved = crate::runtime::Runtime::resolve_url(url, Some(&prev.url));
                if resolved.starts_with("http://") || resolved.starts_with("https://") {
                    return resolved;
                }
                if Path::new(&resolved).exists() {
                    return resolved;
                }
                if resolved != url {
                    return resolved;
                }
            }
        }
        url.to_string()
    }

    fn run_action(
        &mut self,
        action: &Action,
        ctx: &EvalCtx,
        current: &mut Option<crate::runtime::Page>,
    ) -> Result<(), String> {
        if self.depth > 64 {
            return Err("multipage action recursion limit exceeded".into());
        }
        self.depth += 1;
        let res = self.exec_children(&action.node, ctx, current);
        self.depth -= 1;
        res
    }

    fn focus_ctx(&self, ctx: &EvalCtx, current: &Option<crate::runtime::Page>) -> EvalCtx {
        if let Some(page) = current {
            if let Some(item) = page.context_item() {
                return ctx.with_item(item);
            }
        }
        ctx.clone()
    }

    fn eval_expr(&mut self, src: &str, ctx: &EvalCtx, current: &Option<crate::runtime::Page>) -> Result<Sequence, String> {
        let c = self.focus_ctx(ctx, current);
        let expr = parse_query(src).map_err(|e| format!("template expression parse error `{}`: {}", src, e))?;
        self.rt.eval_expr(&expr, &c).map_err(|e| format!("template expression error `{}`: {}", src, e))
    }

    fn eval_bool(&mut self, src: &str, ctx: &EvalCtx, current: &Option<crate::runtime::Page>) -> Result<bool, String> {
        let seq = self.eval_expr(src, ctx, current)?;
        self.rt.effective_boolean(&seq).map_err(|e| e.to_string())
    }

    fn interpolate(&mut self, raw: &str, ctx: &EvalCtx, current: &Option<crate::runtime::Page>) -> Result<String, String> {
        if !raw.contains('{') {
            return Ok(raw.to_string());
        }
        let mut out = String::new();
        let mut i = 0usize;
        let bytes = raw.as_bytes();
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
                let expr = parse_expr_source(inner.trim())?;
                let c = self.focus_ctx(ctx, current);
                let seq = self.rt.eval_expr(&expr, &c).map_err(|e| e.to_string())?;
                let atoms = atomize(&seq).unwrap_or_default();
                out.push_str(&atoms.iter().map(|i| i.string_value()).collect::<Vec<_>>().join(" "));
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

    fn exec_children(
        &mut self,
        node: &NodeRef,
        ctx: &EvalCtx,
        current: &mut Option<crate::runtime::Page>,
    ) -> Result<(), String> {
        for child in node.children() {
            if child.is_element() {
                self.exec_node(&child, ctx, current)?;
            }
        }
        Ok(())
    }

    fn exec_children_except(
        &mut self,
        node: &NodeRef,
        skip_local: &str,
        ctx: &EvalCtx,
        current: &mut Option<crate::runtime::Page>,
    ) -> Result<(), String> {
        for child in node.children() {
            if child.is_element() && child.local_name().eq_ignore_ascii_case(skip_local) {
                continue;
            }
            if child.is_element() {
                self.exec_node(&child, ctx, current)?;
            }
        }
        Ok(())
    }

    fn exec_node(
        &mut self,
        node: &NodeRef,
        ctx: &EvalCtx,
        current: &mut Option<crate::runtime::Page>,
    ) -> Result<(), String> {
        let local = node.local_name().to_ascii_lowercase();
        match local.as_str() {
            "loop" => {
                let var = node.attr_ci("var").unwrap_or("").trim().to_string();
                let list_src = node.attr_ci("list").map(|s| s.to_string());
                let test = node.attr_ci("test").map(|s| s.to_string());
                if let Some(src) = list_src {
                    let items = self.eval_expr(&src, ctx, current)?;
                    for item in items {
                        let loop_ctx = if var.is_empty() {
                            ctx.clone()
                        } else {
                            ctx.push_var(&var, vec![item])
                        };
                        if let Some(condition) = &test {
                            if !self.eval_bool(condition, &loop_ctx, current)? {
                                break;
                            }
                        }
                        self.exec_children(node, &loop_ctx, current)?;
                    }
                } else if let Some(condition) = test {
                    let mut iterations = 0usize;
                    while self.eval_bool(&condition, ctx, current)? {
                        self.exec_children(node, ctx, current)?;
                        iterations += 1;
                        if iterations > 1_000_000 {
                            return Err("multipage loop exceeded 1,000,000 iterations".into());
                        }
                    }
                }
            }
            "page" | "json" => self.exec_page(node, ctx, current)?,
            "include" => {
                let href = node
                    .attr_ci("href")
                    .or_else(|| node.attr_ci("file"))
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if href.is_empty() {
                    return Err("<include> requires an href attribute".into());
                }
                let path = resolve_asset(&href, self.base_dir());
                let source = std::fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read included template `{}`: {}", path, e))?;
                let doc = parse_document_lenient(&source)?;
                let document = NodeRef::document(doc);
                if let Some(root) = document.children().into_iter().find(|child| child.is_element()) {
                    self.exec_node(&root, ctx, current)?;
                }
            }
            "pattern" | "template" => self.apply_pattern_node(node, ctx, current)?,
            "s" | "expression" | "stmt" => self.exec_statement(node, ctx, current)?,
            "variable" => self.exec_variable(node, ctx, current)?,
            "choose" => {
                let mut matched = false;
                for child in node.children() {
                    if !child.is_element() {
                        continue;
                    }
                    let lname = child.local_name().to_ascii_lowercase();
                    if lname == "when" {
                        let test = child.attr_ci("test").unwrap_or("false()").to_string();
                        if self.eval_bool(&test, ctx, current)? {
                            self.exec_children(&child, ctx, current)?;
                            matched = true;
                            break;
                        }
                    } else if lname == "otherwise" {
                        self.exec_children(&child, ctx, current)?;
                        matched = true;
                        break;
                    }
                }
                let _ = matched;
            }
            "if" => {
                let test = node.attr_ci("test").unwrap_or("false()").to_string();
                if self.eval_bool(&test, ctx, current)? {
                    self.exec_children(node, ctx, current)?;
                }
            }
            "try" => {
                let res = self.exec_children_except(node, "catch", ctx, current);
                if let Err(e) = res {
                    let code = error_code_from_message(&e);
                    let catches: Vec<NodeRef> = node
                        .children()
                        .into_iter()
                        .filter(|c| c.is_element() && c.local_name().eq_ignore_ascii_case("catch"))
                        .collect();
                    let mut handled = false;
                    for catch in catches {
                        let errors_attr = catch.attr_ci("errors").map(|s| s.to_string());
                        if catch_matches(errors_attr.as_deref(), &code) {
                            self.exec_children(&catch, ctx, current)?;
                            handled = true;
                            break;
                        }
                    }
                    if !handled {
                        return Err(e);
                    }
                }
            }
            "call" => {
                let name_raw = node.attr_ci("action").unwrap_or("").to_string();
                let name = self.interpolate(&name_raw, ctx, current)?;
                if let Some(act) = find_action(self.template, &name).cloned() {
                    self.run_action(&act, ctx, current)?;
                } else if !name.ends_with('?') {
                    return Err(format!("multipage action `{}` not found", name));
                }
            }
            "action" | "actions" => self.exec_children(node, ctx, current)?,
            "post" | "when" | "otherwise" | "catch" | "meta" => {}
            _ => {
                // Unknown wrapper elements are transparent.
                self.exec_children(node, ctx, current)?;
            }
        }
        Ok(())
    }

    fn exec_statement(
        &mut self,
        node: &NodeRef,
        ctx: &EvalCtx,
        current: &mut Option<crate::runtime::Page>,
    ) -> Result<(), String> {
        if let Some(test) = node.attr_ci("test") {
            if !self.eval_bool(test, ctx, current)? {
                return Ok(());
            }
        }
        let src = node.string_value();
        if src.trim().is_empty() {
            return Ok(());
        }
        let c = self.focus_ctx(ctx, current);
        let expr = parse_query(&src).map_err(|e| format!("template statement parse error: {}", e))?;
        let base = self.rt.assignment_log.len();
        let result = self.rt.eval_expr(&expr, &c);
        match result {
            Ok(_) => {
                if self.emit_assignments {
                    // Assignments stay in the log; the caller will print them.
                } else {
                    // Statements update variables silently in a template.
                    let _ = self.rt.assignment_log.split_off(base);
                }
            }
            Err(e) => {
                let _ = self.rt.assignment_log.split_off(base);
                return Err(format!("template statement error: {}", e));
            }
        }
        Ok(())
    }

    fn exec_variable(
        &mut self,
        node: &NodeRef,
        ctx: &EvalCtx,
        current: &mut Option<crate::runtime::Page>,
    ) -> Result<(), String> {
        let name = node.attr_ci("name").unwrap_or("").trim().to_string();
        if name.is_empty() {
            return Ok(());
        }
        if let Some(test) = node.attr_ci("test") {
            if !self.eval_bool(test, ctx, current)? {
                return Ok(());
            }
        }
        // Xidel's value attribute is a literal string. Only the element's
        // text content is evaluated as an XPath/XQuery expression. Treating
        // value="hello" as an expression selects a nonexistent <hello> child
        // instead of producing the string "hello".
        let seq = if let Some(value) = node.attr_ci("value") {
            vec![Item::String(value.to_string())]
        } else {
            let src = node.string_value();
            let c = self.focus_ctx(ctx, current);
            let expr =
                parse_query(&src).map_err(|e| format!("template variable parse error: {}", e))?;
            let base = self.rt.assignment_log.len();
            let evaluated = self
                .rt
                .eval_expr(&expr, &c)
                .map_err(|e| format!("template variable error: {}", e))?;
            let _ = self.rt.assignment_log.split_off(base);
            evaluated
        };
        self.rt.set_global(&name, seq);
        Ok(())
    }

    fn exec_page(
        &mut self,
        node: &NodeRef,
        ctx: &EvalCtx,
        current: &mut Option<crate::runtime::Page>,
    ) -> Result<(), String> {
        if let Some(test) = node.attr_ci("test") {
            if !self.eval_bool(test, ctx, current)? {
                return Ok(());
            }
        }
        let url_raw = node.attr_ci("url").unwrap_or("").to_string();
        let (url_interp, request_props) = if let Some(inner) = whole_brace_expression(&url_raw) {
            let c = self.focus_ctx(ctx, current);
            let expr = parse_expr_source(inner)?;
            let seq = self
                .rt
                .eval_expr(&expr, &c)
                .map_err(|e| format!("page URL error: {}", e))?;
            if let Some(Item::Object(props)) = seq.first() {
                (String::new(), Some(props.clone()))
            } else {
                let atoms = atomize(&seq).unwrap_or_default();
                (
                    atoms
                        .iter()
                        .map(|item| item.string_value())
                        .collect::<Vec<_>>()
                        .join(" "),
                    None,
                )
            }
        } else {
            (self.interpolate(&url_raw, ctx, current)?, None)
        };
        let mut opts = self.rt.request_options.clone();
        let url = if let Some(props) = request_props {
            let raw_url = object_get(&props, "url")
                .or_else(|| object_get(&props, "href"))
                .and_then(|sequence| sequence.first())
                .map(|item| item.string_value())
                .unwrap_or(url_interp);
            crate::engine::apply_request_object(&mut opts, &props);
            self.resolve_page_url(&raw_url, current)
        } else {
            self.resolve_page_url(&url_interp, current)
        };
        if let Some(m) = node.attr_ci("method") {
            opts.method = Some(self.interpolate(m, ctx, current)?);
        }
        for child in node.children() {
            if child.is_element() && child.local_name().eq_ignore_ascii_case("header") {
                let name = child.attr_ci("name").unwrap_or("").trim().to_string();
                if name.is_empty() {
                    continue;
                }
                let raw = child
                    .attr_ci("value")
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| child.string_value());
                let value = self.interpolate(&raw, ctx, current)?;
                opts.headers.push((name, value));
            }
        }
        // Collect post-data children.
        let mut post_parts: Vec<String> = Vec::new();
        for child in node.children() {
            if child.is_element() && child.local_name().eq_ignore_ascii_case("post") {
                let raw = child
                    .attr_ci("value")
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| child.string_value());
                let val = self.interpolate(&raw, ctx, current)?;
                if let Some(name) = child.attr_ci("name") {
                    let mut ser = url::form_urlencoded::Serializer::new(String::new());
                    ser.append_pair(name, &val);
                    post_parts.push(ser.finish());
                } else {
                    post_parts.push(val);
                }
            }
        }
        if !post_parts.is_empty() {
            opts.post_data = Some(post_parts.join("&"));
        }
        let page = self.rt.load_url(&url, &opts)?;
        if page.skipped {
            *current = None;
            return Ok(());
        }
        self.rt.set_page_globals(&page);
        // Apply templateFile attribute.
        if let Some(tf) = node.attr_ci("templateFile").or_else(|| node.attr_ci("templatefile")) {
            let path = resolve_asset(tf, self.base_dir());
            let src = std::fs::read_to_string(&path)
                .map_err(|e| format!("cannot read template file `{}`: {}", path, e))?;
            *current = Some(page.clone());
            let pat = parse_pattern(&src)?;
            self.apply_pattern(&pat, ctx, current)?;
            return Ok(());
        }
        *current = Some(page);
        // Template / pattern children inside <page>.
        for child in node.children() {
            if child.is_element() {
                let lname = child.local_name().to_ascii_lowercase();
                if lname == "template" || lname == "pattern" {
                    self.apply_pattern_node(&child, ctx, current)?;
                }
            }
        }
        Ok(())
    }

    fn apply_pattern_node(
        &mut self,
        node: &NodeRef,
        ctx: &EvalCtx,
        current: &mut Option<crate::runtime::Page>,
    ) -> Result<(), String> {
        let src = if let Some(href) = node.attr_ci("href") {
            let path = resolve_asset(href, self.base_dir());
            std::fs::read_to_string(&path).map_err(|e| format!("cannot read pattern file `{}`: {}", path, e))?
        } else {
            node.inner_xml()
        };
        if src.trim().is_empty() {
            return Ok(());
        }
        let pat = parse_pattern(&src)?;
        self.apply_pattern(&pat, ctx, current)
    }

    fn apply_pattern(
        &mut self,
        pattern: &crate::pattern::Pattern,
        ctx: &EvalCtx,
        current: &mut Option<crate::runtime::Page>,
    ) -> Result<(), String> {
        let Some(page) = current.as_ref() else {
            return Ok(());
        };
        let Some(doc) = page.doc.clone() else {
            return Ok(());
        };
        let c = ctx.clone();
        let outcome = run_pattern(self.rt, pattern, &doc, &c).map_err(|e| format!("pattern error: {}", e))?;
        let mut converted: Vec<PatEvent> = Vec::new();
        for ev in outcome.events {
            match ev {
                PatEvent::Value(item) => {
                    self.rt.set_global("_result", vec![item.clone()]);
                    converted.push(PatEvent::Assign("_result".into(), vec![item]));
                }
                other => converted.push(other),
            }
        }
        if self.emit_assignments {
            for ev in &converted {
                if let PatEvent::Assign(name, seq) = ev {
                    self.rt.assignment_log.push((name.clone(), seq.clone()));
                }
            }
        }
        self.events.extend(converted);
        Ok(())
    }
}

#[allow(dead_code)]
fn _action_name(action: &Action) -> &str {
    action_id_matches(action.id.as_deref())
}
