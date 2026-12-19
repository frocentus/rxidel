//! Execution engine: page-centric evaluation of processing contexts,
//! extraction chains, following links and structured output records.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::css::SelectorList;
use crate::dom::{InputFormat, NodeRef};
use crate::http::RequestOptions;
use crate::output::{OutputOptions, Record};
use crate::pattern::{parse_pattern, run_pattern, PatEvent, Pattern};
use crate::program::{
    Action, Context, DataSource, ExtractKind, ExtractSpec, FollowSpec, InputSpec, Program,
};
use crate::runtime::{Page, Runtime};
use crate::value::{object_get, Item, Sequence};
use crate::xpath::ast::Expr;
use crate::xpath::eval::EvalCtx;
use crate::xpath::parser::{
    parse_query_with_options_and_namespaces, ParseOptions,
};

#[derive(Clone, Debug)]
pub struct EngineOptions {
    pub allow_repetitions: bool,
    pub silent: bool,
    pub verbose: bool,
    pub print_received_headers: bool,
}

impl Default for EngineOptions {
    fn default() -> Self {
        EngineOptions {
            allow_repetitions: false,
            silent: false,
            verbose: false,
            print_received_headers: false,
        }
    }
}

#[derive(Clone)]
pub enum CompiledKind {
    Expr(Expr),
    Css(SelectorList),
    Pattern(Pattern),
}

#[derive(Clone)]
pub struct PageState {
    pub page: Page,
    pub extra_follow: Sequence,
    pub depth: usize,
}

impl PageState {
    fn new(page: Page, depth: usize) -> PageState {
        PageState {
            page,
            extra_follow: Vec::new(),
            depth,
        }
    }
}

pub struct Engine {
    pub runtime: Runtime,
    pub output: OutputOptions,
    pub options: EngineOptions,
    pub records: Vec<Record>,
    pub visited: HashSet<String>,
    compile_cache: HashMap<String, Result<CompiledKind, String>>,
    template_cache: HashMap<String, Result<std::sync::Arc<crate::multipage::Template>, String>>,
    pub pages_loaded: usize,
    pub stdin_cache: Option<String>,
    pub follow_warnings: Vec<String>,
}

struct ExtractStep {
    record: Option<Record>,
}

impl Engine {
    pub fn new(runtime: Runtime, output: OutputOptions, options: EngineOptions) -> Engine {
        Engine {
            runtime,
            output,
            options,
            records: Vec::new(),
            visited: HashSet::new(),
            compile_cache: HashMap::new(),
            template_cache: HashMap::new(),
            pages_loaded: 0,
            stdin_cache: None,
            follow_warnings: Vec::new(),
        }
    }

    fn kind_key(kind: ExtractKind) -> &'static str {
        match kind {
            ExtractKind::Auto => "auto",
            ExtractKind::XPath => "xpath",
            ExtractKind::XQuery => "xquery",
            ExtractKind::Css => "css",
            ExtractKind::Pattern => "pattern",
            ExtractKind::MultiPage => "multipage",
        }
    }

    pub fn parse_compiled(&self, kind: ExtractKind, expr: &str) -> Result<CompiledKind, String> {
        let key = format!("{}:{}", Self::kind_key(kind), expr);
        if let Some(cached) = self.compile_cache.get(&key) {
            return cached.clone();
        }
        let forbid = self.literals_forbidden();
        let options = self.parse_options_for(kind);
        let result = compile_expression(
            kind,
            expr,
            &self.runtime.config.json_mode,
            forbid,
            options,
            &self.runtime.config.cli_namespaces,
            self.runtime.config.no_extended_json,
        );
        result
    }

    fn parse_options_for(&self, _kind: ExtractKind) -> ParseOptions {
        let mode = self.runtime.config.json_mode.to_ascii_lowercase();
        let mut options = ParseOptions::xidel();
        options.allow_json_literals =
            !self.literals_forbidden() && !self.runtime.config.no_json;
        options.allow_json_objects =
            !self.runtime.config.no_json && mode != "standard";
        options.allow_dot_notation = self.runtime.config.dot_notation != Some(false)
            && !(mode == "standard" || mode == "jsoniq");
        options.allow_extended_strings = !self.runtime.config.no_extended_strings;
        options.allow_arrays = !self.runtime.config.no_json;
        options.allow_maps = true;
        options
    }

    fn literals_forbidden(&self) -> bool {
        let mode = self.runtime.config.json_mode.to_ascii_lowercase();
        match self.runtime.config.no_json_literals_explicit {
            Some(v) => v,
            None => self.runtime.config.no_json_literals || mode == "standard",
        }
    }

    fn compile(&mut self, kind: ExtractKind, expr: &str) -> Result<CompiledKind, String> {
        let key = format!("{}:{}", Self::kind_key(kind), expr);
        if let Some(cached) = self.compile_cache.get(&key) {
            return cached.clone();
        }
        let json_mode = self.runtime.config.json_mode.clone();
        let forbid = self.literals_forbidden();
        let options = self.parse_options_for(kind);
        let result = compile_expression(
            kind,
            expr,
            &json_mode,
            forbid,
            options,
            &self.runtime.config.cli_namespaces,
            self.runtime.config.no_extended_json,
        );
        self.compile_cache.insert(key, result.clone());
        result
    }

    pub fn execute(&mut self, program: &Program) -> Result<(), String> {
        let root = program.root;
        self.process_context(program, root, None, 0)?;
        Ok(())
    }

    /// Execute one processing context.  The return value contains the pages
    /// yielded to the parent context: follow targets without a follow child
    /// and pages marked with `yield_data_to_parent`.
    fn process_context(
        &mut self,
        program: &Program,
        ctx_id: usize,
        data: Option<PageState>,
        depth: usize,
    ) -> Result<Vec<PageState>, String> {
        let ctx = program.contexts[ctx_id].clone();
        let had_data = data.is_some();
        let mut yielded: Vec<PageState> = Vec::new();
        let mut queue: VecDeque<(PageState, usize)> = VecDeque::new();

        if let Some(page) = data {
            self.process_context_data(
                program,
                &ctx,
                page,
                0,
                depth,
                &mut queue,
                &mut yielded,
            )?;
        }

        // Load this context's own data sources.  A nested context yields its
        // inputs or follow targets back to the parent context.
        for source in &ctx.data_sources {
            match source {
                DataSource::Input(input) => {
                    if let Some(page) = self.load_context_input(input)? {
                        queue.push_back((page, 0));
                    }
                }
                DataSource::Context(child) => {
                    let pages = self.process_context(program, *child, None, depth)?;
                    for page in pages {
                        queue.push_back((page, 0));
                    }
                }
            }
        }

        // Constant expressions and groups without a data source are still
        // evaluated.  Xidel inserts a fictive `<empty/>` source for these;
        // evaluating the actions without a context item is equivalent for the
        // supported expression subset.
        if !had_data && ctx.data_sources.is_empty() && !ctx.actions.is_empty() {
            self.process_actions_without_data(
                program,
                &ctx,
                depth,
                &mut queue,
                &mut yielded,
            )?;
        }

        if ctx.actions.is_empty() && ctx.follow.is_none() {
            // A context with no actions/follow just passes its data sources
            // (and nested yielded pages) to the parent.
            yielded.extend(queue.into_iter().map(|(page, _)| page));
        } else {
            while let Some((page, start_action)) = queue.pop_front() {
                self.process_context_data(
                    program,
                    &ctx,
                    page,
                    start_action,
                    depth,
                    &mut queue,
                    &mut yielded,
                )?;
            }
        }

        if let Some(next) = ctx.next_sibling {
            let pages = self.process_context(program, next, None, depth)?;
            yielded.extend(pages);
        }
        Ok(yielded)
    }

    fn process_context_data(
        &mut self,
        program: &Program,
        ctx: &Context,
        mut page: PageState,
        start_action: usize,
        depth: usize,
        queue: &mut VecDeque<(PageState, usize)>,
        yielded: &mut Vec<PageState>,
    ) -> Result<(), String> {
        if ctx.yield_data_to_parent {
            yielded.push(page.clone());
        }
        self.runtime.set_page_globals(&page.page);
        for (idx, action) in ctx.actions.iter().enumerate().skip(start_action) {
            match action {
                Action::Extract(spec) => {
                    self.run_extract_action(spec, Some(&mut page))?;
                }
                Action::Download(download) => {
                    self.save_page(&page.page, &download.destination)?;
                }
                Action::Group(group) => {
                    let pages = self.process_context(program, *group, Some(page.clone()), depth)?;
                    for child in pages {
                        queue.push_back((child, idx + 1));
                    }
                    self.runtime.set_page_globals(&page.page);
                }
            }
        }
        if let Some(follow) = &ctx.follow {
            if depth < follow.level {
                let targets = self.follow_targets(follow, &page)?;
                // Reserve all sibling targets before descending into any of
                // them.  This mirrors Xidel's global duplication list and
                // makes recursive follow ordering deterministic.
                let mut children = Vec::new();
                for target in targets {
                    let loaded = match self.load_follow_target(&target) {
                        Ok(page) => page,
                        Err(e) => {
                            if !self.options.silent {
                                eprintln!(
                                    "rxidel: warning: cannot follow {}: {}",
                                    target.url, e
                                );
                            }
                            self.follow_warnings.push(e);
                            continue;
                        }
                    };
                    if loaded.skipped {
                        continue;
                    }
                    if !self.options.allow_repetitions
                        && !self.visited.insert(loaded.identity.clone())
                    {
                        continue;
                    }
                    self.pages_loaded += 1;
                    if self.options.print_received_headers && !loaded.headers.is_empty() {
                        for (k, v) in &loaded.headers {
                            eprintln!("{}: {}", k, v);
                        }
                    }
                    if let Some(dest) = &follow.download {
                        if let Err(e) = self.save_page(&loaded, dest) {
                            if !self.options.silent {
                                eprintln!("rxidel: warning: {}", e);
                            }
                        }
                    }
                    children.push(PageState::new(loaded, depth + 1));
                }
                for child in children {
                    self.runtime.set_page_globals(&child.page);
                    if let Some(follow_to) = ctx.follow_to {
                        self.process_context(program, follow_to, Some(child), depth + 1)?;
                    } else {
                        yielded.push(child);
                    }
                }
            }
        }
        Ok(())
    }

    fn process_actions_without_data(
        &mut self,
        program: &Program,
        ctx: &Context,
        depth: usize,
        queue: &mut VecDeque<(PageState, usize)>,
        _yielded: &mut Vec<PageState>,
    ) -> Result<(), String> {
        for (idx, action) in ctx.actions.iter().enumerate() {
            match action {
                Action::Extract(spec) => {
                    self.run_extract_action(spec, None)?;
                }
                Action::Download(_) => {}
                Action::Group(group) => {
                    let pages = self.process_context(program, *group, None, depth)?;
                    for page in pages {
                        queue.push_back((page, idx + 1));
                    }
                }
            }
        }
        Ok(())
    }

    fn run_extract_action(
        &mut self,
        spec: &ExtractSpec,
        page: Option<&mut PageState>,
    ) -> Result<(), String> {
        if spec.kind == ExtractKind::MultiPage {
            let source = page
                .as_deref()
                .and_then(|state| {
                    state
                        .page
                        .source_path
                        .clone()
                        .or_else(|| {
                            if state.page.url.is_empty() {
                                None
                            } else {
                                Some(state.page.url.clone())
                            }
                        })
                });
            let events = self.execute_multipage(spec, page.as_deref())?;
            if !events.is_empty() {
                self.records.push(Record {
                    events,
                    synthetic: page.is_none(),
                    is_pattern: false,
                    source,
                });
            }
        } else {
            let step = self.execute_extract(spec, page)?;
            if let Some(record) = step.record {
                self.records.push(record);
            }
        }
        Ok(())
    }

    fn load_context_input(&mut self, input: &InputSpec) -> Result<Option<PageState>, String> {
        let page = self.load_input(input)?;
        if page.skipped {
            return Ok(None);
        }
        if !self.options.allow_repetitions && !self.visited.insert(page.identity.clone()) {
            return Ok(None);
        }
        self.pages_loaded += 1;
        if self.options.print_received_headers && !page.headers.is_empty() {
            for (k, v) in &page.headers {
                eprintln!("{}: {}", k, v);
            }
        }
        self.runtime.set_page_globals(&page);
        Ok(Some(PageState::new(page, 0)))
    }

    fn execute_extract(&mut self, spec: &ExtractSpec, mut page: Option<&mut PageState>) -> Result<ExtractStep, String> {
        let compiled = self.compile(spec.kind, &spec.expr)?;
        if let Some(ps) = page.as_deref() {
            self.runtime.set_page_globals(&ps.page);
        }
        self.runtime.query_base_dir = spec.base_dir.clone();
        let page_context: Option<Item> = page.as_deref().and_then(|p| p.page.context_item());
        let page_doc: Option<NodeRef> = page.as_deref().and_then(|p| p.page.doc.clone());
        let ctx = EvalCtx::new(page_context);
        let base_len = self.runtime.assignment_log.len();
        let mut events: Vec<PatEvent> = Vec::new();
        let mut seq: Sequence;
        let is_pattern = matches!(compiled, CompiledKind::Pattern(_));
        match &compiled {
            CompiledKind::Expr(expr) => {
                let result = self
                    .runtime
                    .eval_expr(expr, &ctx)
                    .map_err(|e| format!("evaluation error: {}", e))?;
                seq = result;
                let assignments = self.runtime.assignment_log.split_off(base_len);
                // Assignments performed while evaluating the expression are
                // known before its final result; Xidel prints them first.
                for (name, value) in assignments {
                    events.push(PatEvent::Assign(name, value));
                }
                for it in &seq {
                    events.push(PatEvent::Value(it.clone()));
                }
            }
            CompiledKind::Pattern(pattern) => {
                let Some(node) = page_doc.clone() else {
                    return Ok(ExtractStep { record: None });
                };
                let outcome = run_pattern(&mut self.runtime, pattern, &node, &ctx)
                    .map_err(|e| format!("evaluation error: {}", e))?;
                if !outcome.matched {
                    return Err("pattern matching failed: the pattern did not match the input".into());
                }
                seq = outcome.values.clone();
                events = outcome.events;
            }
            CompiledKind::Css(selector) => {
                seq = Vec::new();
                if let Some(node) = page_doc.clone() {
                    let nodes = crate::css::query_selector_all(&node, selector);
                    seq = nodes.iter().cloned().map(Item::Node).collect();
                    for it in &seq {
                        events.push(PatEvent::Value(it.clone()));
                    }
                }
            }
        }
        // If evaluation produced stray assignment log entries (for example via
        // an implementation detail), attach them now.
        let stray = self.runtime.assignment_log.split_off(base_len);
        for (name, value) in stray {
            events.push(PatEvent::Assign(name, value));
        }
        self.runtime.set_global("result", seq.clone());
        // Capture `_follow` before filtering.
        let mut follow_extra: Sequence = Vec::new();
        for ev in &events {
            if let PatEvent::Assign(name, value) = ev {
                if name == "_follow" {
                    follow_extra.extend(value.clone());
                }
            }
        }
        if let Some(ps) = page.as_deref_mut() {
            ps.extra_follow.extend(follow_extra);
        }
        let filtered = filter_events(&events, &spec.exclude, &spec.include);
        let synthetic = page.is_none();
        let source = page.as_deref().and_then(|state| {
            state.page.source_path.clone().or_else(|| {
                if state.page.url.is_empty() {
                    None
                } else {
                    Some(state.page.url.clone())
                }
            })
        });
        // Pattern matches with no markers produce no output at all.
        let record = if is_pattern && filtered.is_empty() {
            None
        } else {
            Some(Record {
                events: filtered,
                synthetic,
                is_pattern,
                source,
            })
        };
        Ok(ExtractStep { record })
    }

    fn execute_multipage(&mut self, spec: &ExtractSpec, page: Option<&PageState>) -> Result<Vec<PatEvent>, String> {
        let key = format!("{}|{:?}", spec.expr, spec.base_dir);
        let template = if let Some(cached) = self.template_cache.get(&key) {
            cached.clone()?
        } else {
            let parsed = crate::multipage::parse_template(&spec.expr, spec.base_dir.clone());
            self.template_cache.insert(key, parsed.clone());
            parsed?
        };
        self.runtime.current_template = Some(template.clone());
        self.runtime.current_template_base = spec.base_dir.clone();
        if let Some(ps) = page {
            self.runtime.set_page_globals(&ps.page);
        }
        let ctx = EvalCtx::new(page.and_then(|p| p.page.context_item()));
        let events = crate::multipage::execute_selected(
            &mut self.runtime,
            &template,
            spec.template_action.as_deref(),
            &ctx,
        )?;
        Ok(events)
    }

    fn follow_targets(&mut self, follow: &FollowSpec, ps: &PageState) -> Result<Vec<FollowTarget>, String> {
        self.runtime.set_page_globals(&ps.page);
        let compiled = self.compile(follow.kind, &follow.expr)?;
        let ctx = EvalCtx::new(ps.page.context_item());
        let base_len = self.runtime.assignment_log.len();
        let mut items: Sequence = Vec::new();
        match &compiled {
            CompiledKind::Expr(expr) => {
                let seq = self
                    .runtime
                    .eval_expr(expr, &ctx)
                    .map_err(|e| format!("follow expression error: {}", e))?;
                items.extend(seq);
            }
            CompiledKind::Css(selector) => {
                if let Some(node) = ps.page.doc.clone() {
                    items.extend(
                        crate::css::query_selector_all(&node, selector)
                            .into_iter()
                            .map(Item::Node),
                    );
                }
            }
            CompiledKind::Pattern(pattern) => {
                if let Some(node) = ps.page.doc.clone() {
                    let outcome = run_pattern(&mut self.runtime, pattern, &node, &ctx)
                        .map_err(|e| format!("follow pattern error: {}", e))?;
                    items.extend(outcome.values);
                    for (name, value) in outcome.vars {
                        let included = follow.include.is_empty()
                            || follow.include.iter().any(|wanted| wanted == &name);
                        let excluded = follow.exclude.iter().any(|ignored| ignored == &name);
                        if included && !excluded {
                            items.extend(value);
                        }
                    }
                }
            }
        }
        let _ = self.runtime.assignment_log.split_off(base_len);
        // Variables assigned to `_follow` in preceding extracts.
        if !follow.exclude.iter().any(|e| e == "_follow") {
            items.extend(ps.extra_follow.clone());
        }
        let mut targets = Vec::new();
        for it in items {
            self.target_from_item(&it, &ps.page, follow, &mut targets, &ctx)?;
        }
        Ok(targets)
    }

    fn target_from_item(
        &mut self,
        item: &Item,
        current: &Page,
        follow: &FollowSpec,
        targets: &mut Vec<FollowTarget>,
        ctx: &EvalCtx,
    ) -> Result<(), String> {
        match item {
            Item::Array(members) => {
                for m in members {
                    for it in m {
                        self.target_from_item(it, current, follow, targets, ctx)?;
                    }
                }
            }
            Item::Object(props) => {
                let direct = object_get(props, "url")
                    .or_else(|| object_get(props, "href"))
                    .and_then(|v| v.first())
                    .map(|i| i.string_value());
                let mut inline_data: Option<String> = None;
                let source = if let Some(u) = direct {
                    u
                } else if let Some(v) = object_get(props, "data").or_else(|| object_get(props, "input")) {
                    let s = v.first().map(|i| i.string_value()).unwrap_or_default();
                    let t = s.trim_start();
                    if t.starts_with('<') || t.starts_with('{') || t.starts_with('[') {
                        inline_data = Some(s.clone());
                        String::new()
                    } else {
                        s
                    }
                } else {
                    String::new()
                };
                let input_format = object_get(props, "input-format")
                    .and_then(|v| v.first())
                    .and_then(|i| InputFormat::parse(&i.string_value()));
                let mut opts = follow.request.clone();
                apply_request_object(&mut opts, props);
                if let Some(data) = inline_data {
                    targets.push(FollowTarget {
                        url: String::new(),
                        options: opts,
                        input_format,
                        inline_data: Some(data),
                    });
                    return Ok(());
                }
                if source.is_empty() {
                    return Ok(());
                }
                let url = self.resolve_follow_url(&source, &current.url);
                if let Some(url) = url {
                    targets.push(FollowTarget {
                        url,
                        options: opts,
                        input_format,
                        inline_data: None,
                    });
                }
            }
            Item::Node(node) => {
                if node.is_document() {
                    let s = node.string_value();
                    if let Some(url) = self.resolve_follow_url(s.trim(), &current.url) {
                        targets.push(FollowTarget {
                            url,
                            options: follow.request.clone(),
                            input_format: None,
                                                inline_data: None,});
                    }
                    return Ok(());
                }
                if node.is_element() {
                    let lname = node.local_name().to_ascii_lowercase();
                    if lname == "form" {
                        let form_res = self
                            .runtime
                            .call_function("form", vec![vec![item.clone()]], ctx)
                            .map_err(|e| format!("follow form error: {}", e))?;
                        if let Some(Item::Object(props)) = form_res.first() {
                            let url = object_get(props, "url")
                                .and_then(|v| v.first())
                                .map(|i| i.string_value())
                                .unwrap_or_default();
                            if !url.is_empty() {
                                let mut opts = follow.request.clone();
                                apply_request_object(&mut opts, props);
                                targets.push(FollowTarget {
                                    url,
                                    options: opts,
                                    input_format: None,
                                                        inline_data: None,});
                            }
                        }
                        return Ok(());
                    }
                    let attr_name = match lname.as_str() {
                        "a" | "area" | "link" | "base" => "href",
                        "img" | "script" | "iframe" | "frame" | "embed" | "source" | "track"
                        | "input" | "audio" => "src",
                        "video" => node
                            .attr_ci("src")
                            .map(|_| "src")
                            .or_else(|| node.attr_ci("poster").map(|_| "poster"))
                            .unwrap_or("src"),
                        "object" => "data",
                        _ => {
                            if node.attr_ci("href").is_some() {
                                "href"
                            } else if node.attr_ci("src").is_some() {
                                "src"
                            } else if node.attr_ci("data").is_some() {
                                "data"
                            } else {
                                ""
                            }
                        }
                    };
                    let target = if !attr_name.is_empty() {
                        node.attr_ci(attr_name).unwrap_or("").trim().to_string()
                    } else {
                        node.string_value().trim().to_string()
                    };
                    if target.is_empty() {
                        return Ok(());
                    }
                    if let Some(url) = self.resolve_follow_url(&target, &current.url) {
                        targets.push(FollowTarget {
                            url,
                            options: follow.request.clone(),
                            input_format: None,
                                                inline_data: None,});
                    }
                } else if node.is_attribute() {
                    let target = node.string_value();
                    if let Some(url) = self.resolve_follow_url(target.trim(), &current.url) {
                        targets.push(FollowTarget {
                            url,
                            options: follow.request.clone(),
                            input_format: None,
                                                inline_data: None,});
                    }
                }
            }
            other => {
                let s = other.string_value();
                let s = s.trim();
                if s.is_empty() {
                    return Ok(());
                }
                if let Some(url) = self.resolve_follow_url(s, &current.url) {
                    targets.push(FollowTarget {
                        url,
                        options: follow.request.clone(),
                        input_format: None,
                                            inline_data: None,});
                }
            }
        }
        Ok(())
    }

    fn resolve_follow_url(&self, target: &str, base: &str) -> Option<String> {
        let t = target.trim();
        if t.is_empty() {
            return None;
        }
        let lower = t.to_ascii_lowercase();
        if lower.starts_with('#')
            || lower.starts_with("javascript:")
            || lower.starts_with("mailto:")
            || lower.starts_with("tel:")
            || lower.starts_with("data:")
            || lower.starts_with("about:")
        {
            return None;
        }
        let resolved = Runtime::resolve_url(t, if base.is_empty() { None } else { Some(base) });
        // Strip fragments.
        if resolved.starts_with("http://") || resolved.starts_with("https://") {
            if let Ok(mut u) = url::Url::parse(&resolved) {
                u.set_fragment(None);
                return Some(u.to_string());
            }
        }
        if let Some(pos) = resolved.rfind('#') {
            return Some(resolved[..pos].to_string());
        }
        Some(resolved)
    }

    fn load_follow_target(&mut self, target: &FollowTarget) -> Result<Page, String> {
        let fmt = target
            .input_format
            .unwrap_or(self.runtime.config.input_format);
        if let Some(data) = &target.inline_data {
            return self.runtime.parse_page_content(
                data.clone(),
                Some(data.as_bytes().to_vec()),
                None,
                None,
                None,
                fmt,
                None,
            );
        }
        if target.url.starts_with("http://") || target.url.starts_with("https://") {
            let page = self.runtime.fetch_http_page(&target.url, &target.options)?;
            if page.skipped || fmt == InputFormat::Auto {
                return Ok(page);
            }
            self.reparse_page_with_format(page, fmt, &target.url)
        } else if let Some(path) = target.url.strip_prefix("file://") {
            let decoded = crate::runtime::percent_decode(path);
            self.runtime.read_file_source(&decoded, fmt, None)
        } else {
            self.runtime.read_file_source(&target.url, fmt, None)
        }
    }

    fn expand_http_request(&mut self, input: &InputSpec) -> Result<(String, RequestOptions), String> {
        let ctx = EvalCtx::new(None);
        let source = self
            .runtime
            .expand_extended_string(&input.source, &ctx)?;
        let mut opts = input.http.clone();
        if let Some(method) = &opts.method {
            opts.method = Some(
                self.runtime
                    .expand_extended_string(method, &ctx)?,
            );
        }
        if let Some(data) = &opts.post_data {
            opts.post_data = Some(
                self.runtime
                    .expand_extended_string(data, &ctx)?,
            );
        }
        for (name, value) in &mut opts.headers {
            let expanded_name = self.runtime.expand_extended_string(name, &ctx)?;
            let expanded_value = self.runtime.expand_extended_string(value, &ctx)?;
            *name = expanded_name;
            *value = expanded_value;
        }
        for form in &mut opts.form {
            form.name = self.runtime.expand_extended_string(&form.name, &ctx)?;
            form.value = self.runtime.expand_extended_string(&form.value, &ctx)?;
            if let Some(filename) = &form.filename {
                form.filename = Some(self.runtime.expand_extended_string(filename, &ctx)?);
            }
            if let Some(content_type) = &form.content_type {
                form.content_type =
                    Some(self.runtime.expand_extended_string(content_type, &ctx)?);
            }
        }
        Ok((source, opts))
    }

    fn load_input(&mut self, input: &InputSpec) -> Result<Page, String> {
        let src = input.source.as_str();
        if src == "-" {
            if self.stdin_cache.is_none() {
                let cached = self.runtime.config.stdin_content.clone();
                let text = match cached {
                    Some(t) => t,
                    None => {
                        let mut s = String::new();
                        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)
                            .map_err(|e| format!("cannot read stdin: {}", e))?;
                        s
                    }
                };
                self.stdin_cache = Some(text.clone());
                self.runtime.config.stdin_content = Some(text);
            }
            let content = self.stdin_cache.clone().unwrap_or_default();
            let page = self.runtime.parse_page_content(
                content.clone(),
                Some(content.into_bytes()),
                Some(String::new()),
                Some("stdin".into()),
                None,
                input.format,
                None,
            )?;
            return Ok(page);
        }
        if src.starts_with("http://") || src.starts_with("https://") {
            let (url, opts) = self.expand_http_request(input)?;
            let page = self.runtime.fetch_http_page(&url, &opts)?;
            if page.skipped || input.format == InputFormat::Auto {
                return Ok(page);
            }
            return self.reparse_page_with_format(page, input.format, &url);
        }
        if let Some(path) = src.strip_prefix("file://") {
            let path = crate::runtime::percent_decode(path);
            return self.runtime.read_file_source(&path, input.format, input.encoding.as_deref());
        }
        let path = Path::new(src);
        if path.exists() {
            return self
                .runtime
                .read_file_source(src, input.format, input.encoding.as_deref());
        }
        // Inline data if it looks like markup/JSON or is not path-like.
        let trimmed = src.trim_start();
        let explicit_data = trimmed.starts_with('<')
            || trimmed.starts_with('{')
            || trimmed.starts_with('[')
            || trimmed.starts_with('"');
        let path_like = src.contains('/') || src.contains('\\') || {
            let last = src.rsplit(['/', '\\']).next().unwrap_or(src);
            last.rsplit_once('.').map(|(_, ext)| !ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or(false)
        };
        if explicit_data || (!path_like && !src.contains(char::is_whitespace)) || src.contains(char::is_whitespace) {
            return self.runtime.parse_page_content(
                src.to_string(),
                Some(src.as_bytes().to_vec()),
                None,
                None,
                None,
                input.format,
                None,
            );
        }
        // Perhaps a bare host name such as example.org.
        if src.contains('.') && self.runtime.config.allow_network {
            let url = format!("http://{}", src);
            if let Ok(page) = self.runtime.fetch_http_page(&url, &input.http) {
                return Ok(page);
            }
        }
        Err(format!("cannot open input `{}`: no such file or URL", src))
    }

    fn reparse_page_with_format(&mut self, page: Page, format: InputFormat, source: &str) -> Result<Page, String> {
        let mut p = self.runtime.parse_page_content(
            page.raw.clone(),
            page.bytes.clone(),
            Some(page.url.clone()),
            Some(page.identity.clone()),
            page.content_type.clone(),
            format,
            Some(source),
        )?;
        p.headers = page.headers;
        p.status = page.status;
        p.request = page.request;
        p.source_path = page.source_path;
        p.skipped = page.skipped;
        Ok(p)
    }

    /// Save a page to a destination (`-` means stdout, `.` means URL filename).
    pub fn save_page(&mut self, page: &Page, destination: &str) -> Result<(), String> {
        if destination == "-" {
            let data = page
                .bytes
                .clone()
                .unwrap_or_else(|| page.raw.as_bytes().to_vec());
            std::io::stdout()
                .write_all(&data)
                .map_err(|e| format!("cannot write stdout: {}", e))?;
            return Ok(());
        }
        let path = download_path(page, destination);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create directory `{}`: {}", parent.display(), e))?;
            }
        }
        let data = page
            .bytes
            .clone()
            .unwrap_or_else(|| page.raw.as_bytes().to_vec());
        std::fs::write(&path, &data)
            .map_err(|e| format!("cannot write `{}`: {}", path.display(), e))?;
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct FollowTarget {
    url: String,
    options: RequestOptions,
    input_format: Option<InputFormat>,
    inline_data: Option<String>,
}

/// In XQuery mode (and Xidel's auto-detected expression mode) XML entity and
/// character references inside string literals are replaced, e.g. `"&gt;"`
/// evaluates to `>`.  XPath compatibility mode intentionally leaves them
/// untouched.
pub fn decode_xquery_entities(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    let bytes = src.as_bytes();
    while i < bytes.len() {
        // Skip nested comments.
        if src[i..].starts_with("(:") {
            let mut depth = 1usize;
            out.push_str("(:");
            i += 2;
            while i < bytes.len() && depth > 0 {
                if src[i..].starts_with("(:") {
                    depth += 1;
                    out.push_str("(:");
                    i += 2;
                } else if src[i..].starts_with(":)") {
                    depth -= 1;
                    out.push_str(":)");
                    i += 2;
                } else {
                    let ch = src[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        if ch == '"' || ch == '\'' {
            let quote = ch;
            out.push(ch);
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = src[i..].chars().next().unwrap();
                if c == quote {
                    out.push(c);
                    i += 1;
                    if i < bytes.len() && bytes[i] as char == quote {
                        out.push(quote);
                        i += 1;
                        continue;
                    }
                    break;
                }
                if c == '&' {
                    if let Some(semi) = src[i..].find(';') {
                        let name = &src[i + 1..i + semi];
                        if !name.is_empty() && name.len() < 40 && !name.contains(char::is_whitespace) {
                            if let Some(decoded) = crate::dom::resolve_entity(name) {
                                out.push(decoded);
                                i += semi + 1;
                                continue;
                            }
                        }
                    }
                }
                out.push(c);
                i += c.len_utf8();
            }
            continue;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn has_json_extension_dot(src: &str) -> bool {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == q {
                    if i + 1 < bytes.len() && bytes[i + 1] == q {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if b == b'{' && i + 1 < bytes.len() && bytes[i + 1] == b':' {
            // no-op, just keep scanning
        }
        if b == b'}' || b == b']' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == b'.' || bytes[j] == b'/') {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn has_bare_json_literals(src: &str) -> bool {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == q {
                    if i + 1 < bytes.len() && bytes[i + 1] == q {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if src[i..].starts_with("(:") {
            let mut depth = 1usize;
            i += 2;
            while i < bytes.len() && depth > 0 {
                if src[i..].starts_with("(:") {
                    depth += 1;
                    i += 2;
                } else if src[i..].starts_with(":)") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len()
                && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
            {
                i += 1;
            }
            let word = &src[start..i];
            if matches!(word, "true" | "false" | "null") {
                let mut j = i;
                while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                    j += 1;
                }
                if j >= bytes.len() || bytes[j] != b'(' {
                    return true;
                }
            }
            continue;
        }
        i += 1;
    }
    false
}

fn validate_json_mode_source(src: &str, json_mode: &str, forbid_literals: bool) -> Result<(), String> {
    let mode = json_mode.to_ascii_lowercase();
    if forbid_literals && has_bare_json_literals(src) {
        return Err("JSON literals true/false/null are disabled in this mode".into());
    }
    if (mode == "standard" || mode == "jsoniq") && has_json_extension_dot(src) {
        return Err("dot notation on objects/arrays is disabled in this JSON mode".into());
    }
    Ok(())
}

fn compile_expression(
    kind: ExtractKind,
    expr: &str,
    json_mode: &str,
    forbid_literals: bool,
    mut parse_options: ParseOptions,
    namespaces: &HashMap<String, String>,
    no_extended_json: bool,
) -> Result<CompiledKind, String> {
    // An unrecognized `--json-mode` value (including `default`) leaves the
    // mode undefined upstream.  For XPath/XQuery extracts the undefined mode
    // falls back to standard XQuery rules (including disabled JSON literals).
    let default_for_xpath = json_mode.eq_ignore_ascii_case("default")
        && matches!(kind, ExtractKind::XPath | ExtractKind::XQuery);
    let effective_mode = if default_for_xpath {
        "standard"
    } else {
        json_mode
    };
    let effective_forbid = forbid_literals || default_for_xpath;
    if effective_mode.eq_ignore_ascii_case("standard") {
        parse_options.allow_json_objects = false;
        parse_options.allow_dot_notation = false;
    }
    if effective_forbid {
        parse_options.allow_json_literals = false;
    }
    match kind {
        ExtractKind::XPath => {
            validate_json_mode_source(expr, effective_mode, effective_forbid)?;
            if no_extended_json && has_non_jsoniq_json_path(expr) {
                return Err("PXP JSON extensions are disabled".into());
            }
            let ast = parse_query_with_options_and_namespaces(expr, parse_options, namespaces)
                .map_err(|e| format!("cannot parse expression `{}`: {}", expr, e))?;
            Ok(CompiledKind::Expr(ast))
        }
        ExtractKind::XQuery => {
            let source = decode_xquery_entities(expr);
            validate_json_mode_source(&source, effective_mode, effective_forbid)?;
            if no_extended_json && has_non_jsoniq_json_path(&source) {
                return Err("PXP JSON extensions are disabled".into());
            }
            let ast = parse_query_with_options_and_namespaces(&source, parse_options, namespaces)
                .map_err(|e| format!("cannot parse expression `{}`: {}", expr, e))?;
            Ok(CompiledKind::Expr(ast))
        }
        ExtractKind::Css => {
            let list = crate::css::parse_css(expr).map_err(|e| format!("cannot parse CSS selector `{}`: {}", expr, e))?;
            Ok(CompiledKind::Css(list))
        }
        ExtractKind::Pattern => {
            let pat = parse_pattern(expr).map_err(|e| format!("cannot parse pattern `{}`: {}", expr, e))?;
            Ok(CompiledKind::Pattern(pat))
        }
        ExtractKind::Auto => {
            let t = expr.trim();
            if t.starts_with('<') {
                let pat = parse_pattern(expr).map_err(|e| format!("cannot parse pattern `{}`: {}", expr, e))?;
                return Ok(CompiledKind::Pattern(pat));
            }
            let decoded = decode_xquery_entities(expr);
            if no_extended_json && has_non_jsoniq_json_path(&decoded) {
                return Err("PXP JSON extensions are disabled".into());
            }
            match parse_query_with_options_and_namespaces(&decoded, parse_options, namespaces) {
                Ok(ast) => {
                    validate_json_mode_source(&decoded, effective_mode, effective_forbid)?;
                    Ok(CompiledKind::Expr(ast))
                }
                Err(qerr) => match crate::css::parse_css(expr) {
                    Ok(list) => Ok(CompiledKind::Css(list)),
                    Err(_) => Err(format!("cannot parse expression `{}`: {}", expr, qerr)),
                },
            }
        }
        ExtractKind::MultiPage => Err("multipage templates are not supported by this build yet".into()),
    }
}

/// Detect the non-JSONiq object/array property-access extension (`{...}/name`
/// or `[...]/name`) disabled by `--no-extended-json`. Dot access is a separate
/// legacy extension in Xidel and remains controlled by --dot-notation.
fn has_non_jsoniq_json_path(source: &str) -> bool {
    let bytes = source.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'}' && *byte != b']' {
            continue;
        }
        let mut next = index + 1;
        while next < bytes.len() && bytes[next].is_ascii_whitespace() {
            next += 1;
        }
        if next < bytes.len() && bytes[next] == b'/' {
            let following = bytes.get(next + 1).copied();
            if !matches!(following, Some(b'/')) {
                return true;
            }
        }
    }
    false
}

fn filter_events(events: &[PatEvent], exclude: &[String], include: &[String]) -> Vec<PatEvent> {
    events
        .iter()
        .filter(|ev| match ev {
            PatEvent::Assign(name, _) => {
                let included = include.is_empty() || include.iter().any(|i| i == name);
                included && !exclude.iter().any(|e| e == name)
            }
            PatEvent::Value(_) => true,
        })
        .cloned()
        .collect()
}

pub(crate) fn apply_request_object(opts: &mut RequestOptions, props: &[(String, Sequence)]) {
    let mut multipart = false;
    for (k, v) in props {
        let first_str = v.first().map(|i| i.string_value()).unwrap_or_default();
        match k.as_str() {
            "method" => opts.method = Some(first_str.to_ascii_uppercase()),
            "post" | "body" => {
                if !v.is_empty() {
                    opts.post_data = Some(
                        v.iter()
                            .map(|i| match i {
                                Item::Object(entries) => {
                                    let mut ser = url::form_urlencoded::Serializer::new(String::new());
                                    for (ek, ev) in entries {
                                        ser.append_pair(ek, &ev.first().map(|x| x.string_value()).unwrap_or_default());
                                    }
                                    ser.finish()
                                }
                                other => other.string_value(),
                            })
                            .collect::<Vec<_>>()
                            .join("&"),
                    );
                }
            }
            "headers" | "header" => {
                if let Some(Item::Object(entries)) = v.first() {
                    for (ek, ev) in entries {
                        opts.headers
                            .push((ek.clone(), ev.first().map(|x| x.string_value()).unwrap_or_default()));
                    }
                } else {
                    for s in v.iter().map(|i| i.string_value()) {
                        if let Some((hk, hv)) = s.split_once(':') {
                            opts.headers.push((hk.trim().to_string(), hv.trim().to_string()));
                        }
                    }
                }
            }
            "user-agent" | "user_agent" => opts.user_agent = Some(first_str),
            "error-handling" => opts.error_handling = Some(first_str),
            "timeout" => {
                if let Ok(seconds) = first_str.trim().parse::<f64>() {
                    if seconds.is_finite() && seconds > 0.0 {
                        opts.timeout_seconds = Some(seconds);
                    }
                }
            }
            "ca-certificate" | "ca_certificate" => opts.ca_certificate = Some(first_str),
            "ca-directory" | "ca_directory" => opts.ca_directory = Some(first_str),
            "type" => {
                if first_str.to_ascii_lowercase().contains("multipart") {
                    multipart = true;
                }
            }
            "form" => {
                if let Some(Item::Object(entries)) = v.first() {
                    for (fk, fv) in entries {
                        opts.form.push(crate::http::FormField {
                            name: fk.clone(),
                            value: fv.first().map(|i| i.string_value()).unwrap_or_default(),
                            is_file: false,
                            filename: None,
                            content_type: None,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    if multipart && opts.form.is_empty() {
        if let Some(data) = opts.post_data.take() {
            for (name, value) in url::form_urlencoded::parse(data.as_bytes()) {
                opts.form.push(crate::http::FormField {
                    name: name.into_owned(),
                    value: value.into_owned(),
                    is_file: false,
                    filename: None,
                    content_type: None,
                });
            }
        }
    }
}

fn download_path(page: &Page, destination: &str) -> PathBuf {
    let url = &page.url;
    let filename = if url.is_empty() {
        String::new()
    } else {
        let without_query = url.split(['?', '#']).next().unwrap_or(url);
        without_query
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(without_query)
            .to_string()
    };
    let filename = if filename.is_empty() || filename == ".." || filename == "." {
        "index.html".to_string()
    } else {
        filename
    };
    if destination == "." {
        return PathBuf::from(filename);
    }
    let dest_path = Path::new(destination);
    if destination.ends_with('/') || destination.ends_with('\\') || dest_path.is_dir() {
        return dest_path.join(filename);
    }
    dest_path.to_path_buf()
}
