//! The parsed command-line program: processing contexts, actions and data
//! sources.
//!
//! Xidel's command line describes a tree of processing contexts.  A context
//! has data sources and actions, an optional follow expression with a child
//! context, and an optional next sibling.  Grouping with `[` and `]` creates
//! nested contexts; input-only groups become data sources whose inputs feed
//! the parent actions, while groups with actions are applied to the incoming
//! page.  Follow targets are processed by the follow child and unmatched data
//! is yielded back to the parent.

use crate::dom::InputFormat;
use crate::http::RequestOptions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtractKind {
    Auto,
    XPath,
    XQuery,
    Css,
    Pattern,
    MultiPage,
}

impl ExtractKind {
    pub fn parse(s: &str) -> Option<ExtractKind> {
        Some(match s.to_ascii_lowercase().as_str() {
            "auto" => ExtractKind::Auto,
            "xpath" | "xpath2" | "xpath3" | "xpath3.0" | "xpath3.1" | "xpath3.0+" | "xpath3.1+" => {
                ExtractKind::XPath
            }
            "xquery" | "xquery1" | "xquery3" | "xquery3.0" | "xquery3.1" | "xquery1.0" => {
                ExtractKind::XQuery
            }
            "css" | "css3" => ExtractKind::Css,
            "pattern" | "patterns" | "template" | "templates" | "html" | "xml" | "html-pattern" => {
                ExtractKind::Pattern
            }
            "multipage" => ExtractKind::MultiPage,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct InputSpec {
    pub source: String,
    pub http: RequestOptions,
    pub format: InputFormat,
    pub encoding: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ExtractSpec {
    pub expr: String,
    pub kind: ExtractKind,
    pub exclude: Vec<String>,
    pub include: Vec<String>,
    pub template_action: Option<String>,
    /// Directory of the template file (for relative page/pattern references).
    pub base_dir: Option<String>,
}

#[derive(Clone, Debug)]
pub struct FollowSpec {
    pub expr: String,
    pub kind: ExtractKind,
    pub exclude: Vec<String>,
    pub include: Vec<String>,
    pub level: usize,
    pub download: Option<String>,
    pub request: RequestOptions,
}

#[derive(Clone, Debug)]
pub struct DownloadSpec {
    pub destination: String,
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum WorkItem {
    Input(InputSpec),
    Extract(ExtractSpec),
    Follow(FollowSpec),
    Group(Vec<WorkItem>),
    Download(DownloadSpec),
}

/// A data source can be a fetched input or a nested processing context whose
/// processed/followed pages are yielded to its parent.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum DataSource {
    Input(InputSpec),
    Context(usize),
}

/// Actions applied to the data currently processed by a context.
#[derive(Clone, Debug)]
pub enum Action {
    Extract(ExtractSpec),
    Group(usize),
    Download(DownloadSpec),
}

#[derive(Clone, Debug)]
pub struct Context {
    pub data_sources: Vec<DataSource>,
    pub actions: Vec<Action>,
    pub follow: Option<FollowSpec>,
    pub follow_to: Option<usize>,
    pub next_sibling: Option<usize>,
    pub yield_data_to_parent: bool,
    pub parent: Option<usize>,
}

impl Context {
    fn new() -> Context {
        Context {
            data_sources: Vec::new(),
            actions: Vec::new(),
            follow: None,
            follow_to: None,
            next_sibling: None,
            yield_data_to_parent: false,
            parent: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Program {
    pub contexts: Vec<Context>,
    pub root: usize,
}

struct ContextBuilder {
    contexts: Vec<Context>,
    current: usize,
}

impl ContextBuilder {
    fn new() -> ContextBuilder {
        ContextBuilder {
            contexts: vec![Context::new()],
            current: 0,
        }
    }

    fn add_context(&mut self, parent: Option<usize>) -> usize {
        let id = self.contexts.len();
        let mut c = Context::new();
        c.parent = parent;
        self.contexts.push(c);
        id
    }

    fn add_subcontext(&mut self, parent: Option<usize>) -> usize {
        if let Some(p) = parent {
            self.contexts[p].follow_to = Some(self.contexts.len());
        }
        self.add_context(parent)
    }

    fn last_context_in_chain(&self, mut id: usize) -> usize {
        loop {
            if let Some(next) = self.contexts[id].next_sibling {
                id = next;
                continue;
            }
            if let Some(follow) = self.contexts[id].follow_to {
                id = follow;
                continue;
            }
            return id;
        }
    }

    fn add_input(&mut self, input: InputSpec) {
        let current = self.current;
        let parent = self.contexts[current].parent;
        let parent_follows_current = parent
            .map(|p| self.contexts[p].follow_to == Some(current))
            .unwrap_or(false);
        if !self.contexts[current].actions.is_empty() || parent_follows_current {
            let sibling = self.add_context(parent);
            self.contexts[current].next_sibling = Some(sibling);
            self.current = sibling;
        }
        self.contexts[self.current]
            .data_sources
            .push(DataSource::Input(input));
    }

    fn add_extract(&mut self, extract: ExtractSpec) {
        self.contexts[self.current]
            .actions
            .push(Action::Extract(extract));
    }

    fn add_download(&mut self, download: DownloadSpec) {
        self.contexts[self.current]
            .actions
            .push(Action::Download(download));
    }

    fn add_follow(&mut self, follow: FollowSpec) {
        let current = self.current;
        if let Some(Action::Group(group)) = self.contexts[current].actions.last() {
            let group = *group;
            let last = self.last_context_in_chain(group);
            self.contexts[last].yield_data_to_parent = true;
        }
        self.contexts[current].follow = Some(follow);
        let child = self.add_subcontext(Some(current));
        self.current = child;
    }

    fn parse_group(&mut self, items: Vec<WorkItem>) -> usize {
        let outer = self.current;
        let group = self.add_context(None);
        self.current = group;
        self.parse_items(items);
        let inner_current = self.current;

        let group_actions_empty = self.contexts[group].actions.is_empty();
        let group_has_sources = !self.contexts[group].data_sources.is_empty();
        let input_only = inner_current == group && group_actions_empty && group_has_sources;

        let trailing_follow = if inner_current != group && group_has_sources {
            if let Some(parent) = self.contexts[inner_current].parent {
                self.contexts[parent].follow.is_some()
                    && self.contexts[inner_current].actions.is_empty()
            } else {
                false
            }
        } else {
            false
        };

        if input_only || trailing_follow {
            if trailing_follow {
                if let Some(parent) = self.contexts[inner_current].parent {
                    if self.contexts[parent].follow_to == Some(inner_current) {
                        self.contexts[parent].follow_to = None;
                    }
                }
            }
            self.contexts[outer]
                .data_sources
                .push(DataSource::Context(group));
            self.contexts[group].parent = Some(outer);
        } else {
            self.contexts[outer].actions.push(Action::Group(group));
            self.contexts[group].parent = Some(outer);
        }
        self.current = outer;
        group
    }

    fn parse_items(&mut self, items: Vec<WorkItem>) {
        for item in items {
            match item {
                WorkItem::Input(inp) => self.add_input(inp),
                WorkItem::Extract(ex) => self.add_extract(ex),
                WorkItem::Follow(f) => self.add_follow(f),
                WorkItem::Download(d) => self.add_download(d),
                WorkItem::Group(inner) => {
                    self.parse_group(inner);
                }
            }
        }
    }
}

pub fn build_program(items: Vec<WorkItem>) -> Program {
    let mut builder = ContextBuilder::new();
    builder.parse_items(items);

    // A final follow with no actions/data of its own repeats its parent's
    // actions and follows recursively.  This is Xidel's deprecated
    // recursive-follow shorthand (for example `a -e title -f //a`).
    let current = builder.current;
    if let Some(parent) = builder.contexts[current].parent {
        if builder.contexts[current].actions.is_empty()
            && builder.contexts[current].data_sources.is_empty()
        {
            if let Some(follow) = builder.contexts[parent].follow.clone() {
                let actions = builder.contexts[parent].actions.clone();
                builder.contexts[current].follow = Some(follow);
                builder.contexts[current].actions = actions;
                builder.contexts[current].follow_to = Some(current);
            }
        }
    }

    // Wrap command lines like `-e query data1 data2...` into
    // `data1 data2... -e query`.
    let current = builder.current;
    if let Some(root) = builder.contexts.first() {
        if root.parent.is_none()
            && root.next_sibling == Some(current)
            && root.data_sources.is_empty()
            && builder.contexts[current].actions.is_empty()
            && builder.contexts[current].follow.is_none()
        {
            let actions = builder.contexts[0].actions.clone();
            builder.contexts[0].actions.clear();
            builder.contexts[0].next_sibling = None;
            builder.contexts[current].actions = actions;
            builder.contexts[current].parent = None;
            return Program {
                contexts: builder.contexts,
                root: current,
            };
        }
    }

    Program {
        contexts: builder.contexts,
        root: 0,
    }
}
