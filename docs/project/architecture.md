# Architecture

[Documentation index](../README.md) · [Project guide](README.md) · [Overview](overview.md) · [Compatibility](compatibility.md)

This page describes how the Rust implementation is put together and how a
command line becomes output. It is aimed at contributors and at users who need
to reason about grouping, following and evaluation order.

## High-level data flow

```text
argv + XIDEL_OPTIONS
        │
        ▼
   cli.rs  ──►  WorkItems + options
        │
        ▼
 program.rs  ──►  Program { contexts: Vec<Context>, root }
        │              (data sources, actions, follow child, next sibling)
        ▼
 engine.rs  ──►  process_context(ctx, incoming page) -> yielded pages
        │            ├─ extract  ──► CompiledKind (XPath/CSS/Pattern/MultiPage)
        │            ├─ follow   ──► loaded child pages, follow-child context
        │            ├─ group    ──► nested context (action or data source)
        │            └─ download ──► save current/followed page
        │
        ├──► runtime.rs  ──► globals, modules, HTTP, page loading
        ├──► dom.rs      ──► parsed/frozen documents and nodes
        ├──► xpath/      ──► lexer → parser → AST → evaluator/functions
        ├──► css.rs      ──► selector parser/matcher
        ├──► pattern.rs  ──► single-page template matcher
        └──► multipage.rs──► action-template interpreter
        │
        ▼
     Records { value/assignment events }
        │
        ▼
   output.rs  ──►  selected output format
```

The implementation is page-centric and synchronous. HTTP, file reading and
extraction are blocking; there is no async runtime in the application code.
Per-run caches avoid repeatedly compiling expressions and re-reading templates.

## Modules and responsibilities

| Module | Role |
| --- | --- |
| [`src/cli.rs`](../../src/cli.rs) | Parses arguments in original order, handles `XIDEL_OPTIONS`, sticky options, groups and help/version output. Produces `Program`, output options, HTTP options and runtime configuration. |
| [`src/program.rs`](../../src/program.rs) | Defines `InputSpec`, `ExtractSpec`, `FollowSpec`, `DownloadSpec`, `WorkItem`, `DataSource`, `Action` and the `Context` tree. Converts command-line work items into processing contexts, group actions/data sources, follow children, next siblings and recursive trailing follows. |
| [`src/engine.rs`](../../src/engine.rs) | The executor. Loads inputs, maintains visited-page state, walks processing contexts, evaluates extracts, resolves follow targets, applies nested groups, yields pages between contexts, performs downloads, runs multipage templates and handles recursive follows. |
| [`src/runtime.rs`](../../src/runtime.rs) | Owns globals, assignment history/log, modules, current template, HTTP client, base URL and page parsing. Resolves input content into an `InputFormat`, decodes text and sets page globals (`$raw`, `$url`, `$json`, ...). |
| [`src/http.rs`](../../src/http.rs) | Blocking `reqwest` wrapper: request options, headers, multipart fields, cookies, redirect client, proxy/TLS, decoding and response metadata. |
| [`src/dom.rs`](../../src/dom.rs) | Arena DOM and node API. HTML5 parser (html5ever), XML parser (quick-xml), DTD internal entity extraction, HTML/XML serialization, node string values and XML escaping. |
| [`src/value.rs`](../../src/value.rs) | XDM-like value model. `Item` variants, sequences, objects/arrays, JSON conversion, string/number formatting, effective boolean value, comparison/equality and object helpers. |
| [`src/xpath/`](../../src/xpath/) | Query engine. Lexer handles XPath/XQuery tokens; parser builds the AST; evaluator implements value expressions, paths, FLWOR, constructors, functions and calls; `functions.rs` is the built-in library. |
| [`src/css.rs`](../../src/css.rs) | CSS selector parser and matcher over `NodeRef` trees, including attribute/structural/functional selectors. |
| [`src/pattern.rs`](../../src/pattern.rs) | Single-page pattern parser and backtracking structural matcher. Turns marker expressions into assignment/value events and provides the `match()` built-in. |
| [`src/multipage.rs`](../../src/multipage.rs) | Parses `<action>/<actions>` files and executes their action elements against loaded pages. Also implements `x:call-action`/`x:has-action`. |
| [`src/output.rs`](../../src/output.rs) | Renders `Record` events in adhoc, XML, HTML, XML-wrapped, JSON-wrapped, bash and cmd formats, including node pretty-printing and quoting. |
| [`src/app.rs`](../../src/app.rs) | Shared process entry point used by both binaries. |
| [`src/main.rs`](../../src/main.rs), [`src/bin/xidel.rs`](../../src/bin/xidel.rs) | Thin wrappers that call the shared entry point. |

## Command-line program construction

### Parsing into work items

`cli.rs` creates a tree of `WorkItem`s:

```rust
enum WorkItem {
    Input(InputSpec),
    Extract(ExtractSpec),
    Follow(FollowSpec),
    Group(Vec<WorkItem>),
    Download(DownloadSpec),
}
```

`ExtractSpec` and `FollowSpec` carry the expression, expression kind,
include/exclude filters, follow depth, download destination and request
options. The parser keeps options in the same order as the user wrote them.
Groups are represented recursively.

If piped stdin is available and no positional `-` input is present, the CLI may
insert an implicit stdin input. If stdin is used as an expression/template
(`-e -`, `--extract-file -`, `--follow-file -`, `--template-file -`), it is not
inserted as an implicit input as well.

### Building processing contexts

`program.rs::build_program` converts the `WorkItem` tree into
`Program { contexts, root }`, where each `Context` has:

- `data_sources`: direct inputs or nested contexts whose yielded pages feed
  this context;
- `actions`: extracts, nested groups and downloads;
- `follow` plus an optional `follow_to` child context;
- an optional `next_sibling` context;
- `yield_data_to_parent` for pages returned to the parent context.

The conversion mirrors the original Xidel processing-context tree:

1. An input is added to the current context unless that context already has
   actions or is a follow child; in those cases a sibling context is created.
2. A follow stores its expression on the current context and creates a follow
   child context; subsequent actions apply to the followed pages.
3. Closing a group attaches it as a data source when the group only contains
   inputs, or when a trailing follow child yields its targets. Otherwise the
   group becomes an action applied to the incoming page.
4. A follow directly after a group marks the last context of that group with
   `yield_data_to_parent`, so the group's processed page feeds the follow.
5. A trailing follow with no actions or data of its own copies its parent's
   actions and follow and points `follow_to` back to itself, implementing
   Xidel's deprecated recursive-follow shorthand.
6. A leading-operation shorthand such as `-e query input...` is moved to the
   input sibling context.

These rules are the first place to look if an argument-order edge case behaves
differently from Xidel.

## Page-centric execution

### Page and page state

A `Page` contains:

- the raw text and/or parsed bytes;
- a URL/identity and content type;
- an optional DOM document (`doc`);
- an optional parsed JSON sequence (`json`);
- a context item for JSON/text/etc.;
- response headers/status and effective request options.

`PageState` adds the current page and `extra_follow` values collected from
`_follow` assignments. A context may also carry an incoming page from its
parent; that page is processed before the context's own data sources.

### Processing contexts

`process_context` is the core executor. It runs in this order:

1. Apply the context's actions and follow to the incoming page, if any.
2. Load direct inputs (with visited-page deduplication) and process nested
   context data sources, collecting their yielded pages.
3. If there is neither data nor a data source, evaluate constant/group actions
   without a page, mirroring Xidel's fictive empty input.
4. Process queued pages through the remaining actions. A nested group action
   receives the current page, and any pages it yields are queued for subsequent
   actions and the follow. A context with no actions and no follow simply
   yields its data sources to the parent.
5. Process `next_sibling`, if any, and merge its yielded pages.

Action handling:

- **Extract**: compile/evaluate the expression against the current page. If the
  expression produces events, add a `Record`. Pattern handling extracts
  assignments/values separately; unnamed pattern values can be labelled later
  by the renderer.
- **Follow**: evaluate the follow expression on the current page, resolve
  targets, load all child pages, honour `--follow-level` and visited-page
  deduplication, optionally save downloads. All targets are reserved before
  descending, then each child is processed by the follow child context, or is
  returned to the parent when the follow has no child context.
- **Group**: process a nested context with the current page; if the nested
  context yields pages, those pages are processed by the following actions and
  follow.
- **Download**: save the current page to a destination.

All child pages of a follow are loaded and marked visited before descending
into the first child. This gives deterministic cycle handling and reproduces
the upstream sibling ordering, while recursive exploration itself is
depth-first. Sibling contexts attached to a follow context are processed after
each follow target; the global visited set suppresses duplicate pages on later
iterations.

### Following and `_follow`

`follow_targets` evaluates the follow expression using the same compiled
expression machinery as extraction. Results are flattened through:

- arrays (each member considered);
- objects (URL/data/request fields and request options);
- elements (href/src/data attribute selection, with form auto-detection);
- attributes and scalar values (string/URL or inline data);
- `_follow` values supplied by preceding extracts.

Relative URLs are resolved by `Runtime::resolve_url` against the current page
URL or parent directory. Failed loads are warnings; the next target is still
processed.

There is no separate crawl mode: a recursive follow is represented by a
context whose `follow_to` points to itself after the trailing-follow rule in
`build_program`. It stops at the configured follow depth or when no new pages
remain because of the global visited set.

## DOM and value model

### Documents and nodes

Documents are immutable after parsing and shared with `Arc`. A `NodeRef` is a
compact handle `{ doc: Arc<Document>, id: NodeId, attr: Option<usize> }`; node
identity includes both the document sequence and optional attribute index.
Documents contain:

- an arena of nodes (`Node { kind, name, value, parent, children, attrs,
  order, prefix, namespace, ... }`);
- an arena of attributes;
- the raw input and source URL/format;
- a `synthetic` flag for documents built by element constructors. In such a
  document, `fn:root` of a constructed child returns the top-level constructed
  element instead of the synthetic document node, matching Xidel's behavior in
  the JSON tests.

Parsed HTML and XML documents use the same arena. HTML parsing uses html5ever
and converts the rcdom tree into the arena; XML parsing uses quick-xml and
handles namespaces, DOCTYPE/entity declarations, comments and processing
instructions. Serialization methods provide string values, inner/outer XML,
relative and absolute node paths, HTML/XML escaping and pretty-printing support.

### Values and sequences

`Sequence = Vec<Item>` and:

```rust
enum Item {
    Node(NodeRef),
    String(String),
    Bool(bool),
    Int(i64),
    Float(f64),
    Null,
    Object(Vec<(String, Sequence)>),
    Array(Vec<Sequence>),
    Function(Rc<FunctionValue>),
}
```

The model is deliberately JSON-friendly:

- map properties are ordered `(String, Sequence)` pairs;
- array members are `Sequence`s, which allows JSONiq-style empty members and
  sequences;
- object/array literals can be converted to JSON with `sequence_to_json`;
- JSON input conversion is JSON-mode aware (`json_to_sequence` vs the legacy
  null-item representation);
- comparisons use a weakly typed, numeric-aware/natural string comparison that
  emulates common Xidel behavior rather than strict W3C numeric promotion;
- `Item` also carries function items for inline functions, named references and
  higher-order built-ins.

### JSON mode awareness

The same JS-like/JSONiq source syntax is interpreted differently according to
`--json-mode`. The evaluator consults the runtime JSON mode for:

- how JSON nulls become empty sequences or null items;
- whether array literals flatten member sequences (JSONiq/deprecated);
- whether object literals use JSONiq single-item/null/array conversion;
- whether quoted node values are copied into standalone synthetic documents;
- where bare JSON literals are permitted by the CLI/parser validation layer.

This keeps the parser largely shared while isolating the semantic differences
at evaluation and input conversion points.

## XPath/XQuery engine

### Front end

The lexer produces lazy tokens with source offsets. It understands comments
(`(: ... :)`), string literals, extended strings, numbers/names, operators and
JSONiq-style object/array punctuation. The recursive-descent parser builds the
AST in [`src/xpath/ast.rs`](../../src/xpath/ast.rs), including:

- paths/axes/steps with predicates and general step expressions;
- function calls, dynamic calls, lookups and arrow expressions;
- FLWOR clauses, conditionals, switch, quantified expressions and ranges;
- direct/computed constructors, maps/arrays, closures and named references;
- prolog declarations and module imports;
- assignments to variables and lookup paths.

Some syntax is parsed even where semantics are approximate (for example window
clause start/end conditions); the parser behavior is documented in the user
guide rather than hidden.

### Evaluation

The evaluator walks the AST with an `EvalCtx` containing the context item,
position/size, local variables and closure captures. Runtime state (globals,
function definitions, assignment log, HTTP client, modules, current template,
base URL, page info) lives in `Runtime`. The engine caches compiled expressions
by `(kind, expression)`.

Evaluation separates:

- **expression values**: pure-ish results;
- **assignment events**: recorded in the runtime assignment log;
- **binding environment**: `for`/`let` variables are context-local, while
  Xidel `:=` assignments modify globals.

Built-in functions are dispatched by prefix and local name in
[`src/xpath/functions.rs`](../../src/xpath/functions.rs). Prefix-specific
families (`xs`, `math`, `map`, `array`, `jn`/`libjn`/`jsoniq`, `file`, `x`)
have their own dispatch functions; many extension functions are also available
unprefixed. Errors use QName-like codes (for example `FORG0001`, `XPTY0004`)
carried in `XError`, which are used by multipage catch matching and displayed
in evaluation diagnostics.

## CSS, pattern and multipage engines

### CSS

`css.rs` parses a selector list into compound selectors with combinators and
simple selectors for type/class/id, attributes, pseudo-classes and functional
pseudo-classes. Matching is performed over arena nodes with parent/sibling
relationships. The CSS engine is also used by the `--css` extraction option,
the `css()` extension function and CSS follows.

### Patterns

`pattern.rs` parses an HTML/XML-like pattern with special markers and template
controls. It builds a structural plan and performs ordered matching with
backtracking, candidate scanning and quantifier/loop handling. Marker
expressions are evaluated in the runtime; assignments produce `PatEvent`s.
The pattern result feeds output rendering, `match()` and multipage patterns.

### Multipage templates

`multipage.rs` parses `<actions>`/`<action>` trees into actions and interprets
them with a small statement runner. It supports pages, inline/file patterns,
variables, list loops, conditionals, choose/when/otherwise, statements,
try/catch and calls. Action execution uses the same page-loading and pattern
machinery as the rest of the engine; variables are stored in `Runtime` globals
so later expressions and actions can read them.

## Output pipeline

The engine records `PatEvent`s rather than writing strings as it goes. The
renderer receives all records and the `OutputOptions` and then produces one
string. This separation enables:

- adhoc assignment formatting (`name := value`);
- XML/HTML wrappers and node indentation;
- XML/JSON-wrapped output with duplicate assignments grouped;
- shell output with array handling for repeated variables;
- consistent header/footer/separator/declaration handling.

Rendering after execution also means an execution error does not leave a
partially rendered normal output stream (warnings may already have been written
to stderr).

## Testing architecture

The repository has several test layers:

1. **Hand-written CLI integration tests** in
   [`tests/cli.rs`](../../tests/cli.rs) use `std::process::Command` against the
   built binary and assert stdout, exit status and key behavior.
2. **Documentation-contract tests** in
   [`tests/docs_examples.rs`](../../tests/docs_examples.rs) exercise examples
   and contracts from the guides; [`tests/docs_links.rs`](../../tests/docs_links.rs)
   checks Markdown links/anchors/reachability; and
   [`tests/http_local.rs`](../../tests/http_local.rs) drives a loopback test
   server for HTTP, POST, forms, cookies, redirects, downloads and follow
   behavior without external network access;
   [`tests/stage2_language.rs`](../../tests/stage2_language.rs) covers group
   by, typeswitch, namespace/static-context behavior, version modes and
   selected standard functions;
   [`tests/stage3_features.rs`](../../tests/stage3_features.rs) covers timeout,
   bounded retries, CA trust over a loopback TLS server, configurable
   indentation width, in-place writes and stdin POST/method behavior; and
   [`tests/upstream_issues.rs`](../../tests/upstream_issues.rs) holds focused
   regressions from upstream issue triage.
3. **Converted upstream compatibility tests** in
   [`tests/upstream_compat.rs`](../../tests/upstream_compat.rs) run all 534
   cases generated from upstream shell scripts against a loopback HTTP mock and
   a temporary file-module workspace, compare stdout with fixtures using the
   upstream runner's semantics, track known gaps, and write a Markdown report.

The compatibility test data is generated once and committed; running `cargo
test` does not require Python or an upstream checkout. See
[Testing](testing.md) for details.

## Design trade-offs

- **Compatibility over strictness.** Xidel is weakly typed and full of
  convenience behavior; the evaluator keeps that shape (natural string
  comparison, global assignments, JSON modes) rather than implementing a full
  W3C type system.
- **Small explicit engines.** CSS, patterns and multipage are separate modules
  instead of being forced into the XPath parser, which keeps behavior
  understandable and testable.
- **Blocking, synchronous I/O.** Simpler execution and deterministic ordering
  are prioritized over async throughput; this suits a CLI tool and keeps the
  implementation small.
- **Arena DOM instead of pointer graphs.** Shared `Arc` documents make nodes
  cheap to clone and refer to while avoiding reference cycles and unsafe code.
- **Visible compatibility debt.** Known gaps are listed and tested rather than
  described as supported. This is reflected in the documentation and report.

[Back to documentation index](../README.md)
