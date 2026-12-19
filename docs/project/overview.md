# Project overview

[Documentation index](../README.md) · [Project guide](README.md) · [Architecture](architecture.md)

`rxidel` is a Rust reimplementation of the Xidel command-line data
extraction tool. The repository contains:

- a library crate with the CLI parser, HTTP client, DOM, XPath/XQuery engine,
  CSS selector engine, pattern/multipage engines and output renderers;
- two equal binaries, `rxidel` and `xidel`;
- a converted copy of the upstream Xidel test suite with a Rust test harness
  and a measured compatibility report;
- user and project documentation.

The original Xidel is a Free Pascal program by Benito van der Zander, built on
the Internet Tools library. Its homepage is
<https://www.videlibri.de/xidel.html> and its public source mirrors include
<https://github.com/benibela/xidel>. This repository uses the official
behavioral documentation as its compatibility reference and preserves the
upstream test data and expected outputs for regression measurement.

## Why a Rust implementation?

The rewrite is intended to preserve the practical command-line workflow of
Xidel while providing a native Rust codebase that is easy to build, embed and
extend:

- **single-binary CLI** with no runtime dependency on the Pascal runtime;
- **safe implementation** without explicit `unsafe` code in the source tree;
- **explicit execution model**: inputs, extracts, follows, groups and multipage
  actions are represented as ordinary Rust data structures;
- **measurable compatibility**: upstream test cases are converted into
  executable Rust tests, with known gaps tracked explicitly instead of being
  hidden;
- **documentation that matches the code**: features are documented alongside
  the compatibility tests that exercise them.

## Goals

1. Reproduce the common Xidel CLI experience:
   - URLs, files, stdin and inline data as inputs;
   - XPath/XQuery, CSS, pattern templates and multipage templates;
   - extraction, following, forwarding control through `_follow`, downloads;
   - adhoc, XML, HTML, JSON-wrapped, XML-wrapped, bash and cmd output;
   - modules, variables, HTTP requests, forms and common file functions.
2. Preserve the observable details that scripts depend on: left-to-right
   processing, grouping, page deduplication, output assignment syntax and
   Xidel-style convenience functions.
3. Measure compatibility against the upstream test corpus rather than relying
   only on hand-written examples.
4. Keep known differences visible and manageable through a known-gaps list and
   compatibility report.

## Non-goals and current scope limits

This project is not a line-for-line port of the Pascal source, and it does not
aim to be a complete W3C XQuery processor or a complete clone of every Xidel
extension:

- XML Schema validation, schema-aware types and XQuery Update Facility are not
  implemented.
- The full W3C XQuery 3.1 and XPath 3.1 function library is not implemented;
  see [Function reference](../user/functions.md) and
  [Compatibility](compatibility.md).
- Some advanced XQuery syntax (full window semantics, complete schema-aware
  static typing) is absent or approximate; FLWOR `group by`, `typeswitch`,
  expression `try`/`catch` and version/extension modes are implemented.
- `t:switch`, `t:siblings`, `t:meta` policy settings and template namespace
  tuning are not implemented; `t:read`, `t:s`, `t:match-text` and `t:element`
  are supported.
- Multipage templates support pages/JSON, variables, list/condition loops,
  includes, headers, wildcard try/catch, request-object URLs and CLI HTTP-option
  inheritance, but not every deeper action/changelog edge case.
- Raw/binary POST-file bodies, dynamic download destinations, general
  inter-request `--wait` delays and output encoding/key-order/color styling are
  still limited; see the [feature roadmap](roadmap.md).

The converted upstream suite executes network cases against a loopback mock and
file-module cases in a portable temporary workspace. All 534 cases across the
local, network and file-module classes match; the known-gap lists are retained
as empty arrays for future regressions.

## Relationship to upstream Xidel

Xidel combines several languages in one tool:

| Upstream feature | Official documentation | rxidel status |
| --- | --- | --- |
| XPath/XQuery | [XPath](https://www.w3.org/TR/xpath-31/), [XQuery](https://www.w3.org/TR/xquery-31/) | Broad practical subset; see [Querying](../user/querying.md) |
| JSONiq/JSON access | [JSONiq spec](https://www.jsoniq.org/docs/JSONiqExtensionToXQuery/html-single/index.html) | Supported with mode-specific semantics and some known edge gaps |
| CSS 3 selectors | Homepage feature list | Common CSS selector support |
| Pattern matching | [Pattern page](https://www.benibela.de/documentation/internettools/extendedhtmlparser.THtmlTemplateParser.html) | Core template/marker/loop support; advanced commands partial |
| Multipage templates | [Multipage page](https://www.benibela.de/documentation/internettools/multipagetemplate.TMultiPageTemplate.html) | Core actions/pages/patterns/variables/loops/conditionals/try-catch |
| HTTP/follow/forms | [Xidel readme](https://www.videlibri.de/xidel_readme.txt) | Supported; some compatibility options are no-ops |
| Function library | [Function list](https://www.benibela.de/documentation/internettools/xpath-functions.html) | Implemented subset, listed in the user guide |
| Upstream test corpus | `tests/` in the upstream repository | Converted into Rust tests and fixtures |

The official project page also reports XQTS and EXPath results for upstream
Xidel. Those numbers belong to the Pascal implementation and are **not** a
claim about `rxidel`; this project reports its own converted-corpus
measurement.

## Repository map

| Path | Contents |
| --- | --- |
| [`src/cli.rs`](../../src/cli.rs) | Argument parsing, help text, `XIDEL_OPTIONS`, grouping |
| [`src/program.rs`](../../src/program.rs) | Work items, batching, group flattening, crawl detection |
| [`src/engine.rs`](../../src/engine.rs) | Page-centric execution, extraction, following and crawling |
| [`src/runtime.rs`](../../src/runtime.rs) | Globals, page storage, HTTP loading, modules |
| [`src/dom.rs`](../../src/dom.rs) | Arena DOM, HTML/XML parsers, serialization and node helpers |
| [`src/value.rs`](../../src/value.rs) | Value model, arrays/objects, JSON conversion, comparisons |
| [`src/xpath/`](../../src/xpath/) | Lexer, parser, AST, evaluator and built-in functions |
| [`src/css.rs`](../../src/css.rs) | CSS parser and matcher |
| [`src/pattern.rs`](../../src/pattern.rs) | Pattern parser, matcher and `match()` helper |
| [`src/multipage.rs`](../../src/multipage.rs) | Multipage template parser and action interpreter |
| [`src/http.rs`](../../src/http.rs) | Blocking HTTP client, forms, headers, cookies, decoding |
| [`src/output.rs`](../../src/output.rs) | Adhoc/XML/HTML/JSON/shell renderers |
| [`tests/cli.rs`](../../tests/cli.rs) | Hand-written CLI integration tests |
| [`tests/docs_examples.rs`](../../tests/docs_examples.rs) | Executable examples and contracts from the guides |
| [`tests/docs_links.rs`](../../tests/docs_links.rs) | Markdown link/anchor/reachability checks |
| [`tests/http_local.rs`](../../tests/http_local.rs) | Loopback HTTP contract tests |
| [`tests/upstream_issues.rs`](../../tests/upstream_issues.rs) | Regression checks from upstream issue triage |
| [`tests/upstream_compat.rs`](../../tests/upstream_compat.rs) | Converted upstream test-suite runner |
| [`tests/upstream_corpus/`](../../tests/upstream_corpus/) | Upstream input data and expected-output fixtures |
| [`tools/convert_upstream_tests.py`](../../tools/convert_upstream_tests.py) | Conversion script for the upstream test scripts |
| [`tools/known_gaps.json`](../../tools/known_gaps.json) | Explicit local incompatibility list (currently empty) |
| [`tools/known_gaps_network.json`](../../tools/known_gaps_network.json) | Known network-case incompatibilities (currently empty) |
| [`tools/known_gaps_file_module.json`](../../tools/known_gaps_file_module.json) | Known file-module incompatibilities (currently empty) |

## Current status

- Version: `0.1.0` (package metadata in [`Cargo.toml`](../../Cargo.toml)).
- License: GPL-3.0-or-later.
- Test suite: `cargo test` runs hand-written CLI tests, Stage 2 language tests,
  Stage 3 HTTP/CLI/output tests, Stage 4 pattern/template/file-module tests,
  documentation-contract tests, loopback HTTP/TLS tests, upstream-issue
  regression checks and the converted upstream compatibility suite.
- Documentation: the user and project guides are checked by the Markdown
  link/anchor/reachability test.
- Converted upstream inventory: **534 cases**, all executed. Local: **462 /
  462 (100.00%)**; network (loopback mock): **37 / 37 (100.00%)**; file module
  (portable workspace): **35 / 35 (100.00%)**.
- Overall converted-fixture compatibility: **534 / 534 (100.00%)**, with **0
  known gaps** and **0 unexpected active failures**. See
  [Testing](testing.md) and [Compatibility](compatibility.md).

## Documentation and build references

- [Getting started](../user/getting-started.md)
- [User guide](../user/README.md)
- [Architecture](architecture.md)
- [Testing](testing.md)
- [Development](development.md)
- [Compatibility](compatibility.md)
- [Upstream sources](upstream-sources.md)
- [Upstream issue triage](upstream-issues.md)
- [Feature roadmap](roadmap.md)

[Back to documentation index](../README.md)
