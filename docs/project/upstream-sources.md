# Upstream sources

[Documentation index](../README.md) · [Project guide](README.md) · [Overview](overview.md) · [Compatibility](compatibility.md)

The documentation in this repository was written after reviewing the official
Xidel homepage and its linked documentation. The pages were retrieved on
2026-12-18. External pages can change; this page records what was used and how
each source maps to the Rust implementation.

## Sources consulted

| Source | URL | Used for |
| --- | --- | --- |
| Xidel homepage | <https://www.videlibri.de/xidel.html> | Feature overview, examples, links, download/source context, upstream project history |
| Xidel readme | <https://www.videlibri.de/xidel_readme.txt> | Command-line basics, expression kinds, recursion/argument order/grouping, XPath/XQuery extensions, CSS, pattern basics, multipage basics, input/output formats, HTTP request options |
| Website function list | <https://www.benibela.de/documentation/internettools/xpath-functions.html> | Upstream function universe, function categories, examples and W3C links |
| Pattern matching reference | <https://www.benibela.de/documentation/internettools/extendedhtmlparser.THtmlTemplateParser.html> | Pattern semantics, markers, loops, control commands, text/attribute matching, short notation |
| Multipage template reference | <https://www.benibela.de/documentation/internettools/multipagetemplate.TMultiPageTemplate.html> | Action format, page/pattern/variable/loop/choose/call/try elements, error-code matching |
| FAQ wiki | <https://github.com/benibela/xidel/wiki/Frequently-asked-questions> | Practical questions on last nodes, attributes, text matching, defaults, node deletion, shell pipes |
| Caveats wiki | <https://github.com/benibela/xidel/wiki/Caveats> | `/` node ordering/deduplication, FLWOR caveats, dynamic index/random pitfalls |
| XQTS evaluation page | <https://www.benibela.de/documentation/internettools/xqts.html> | Understanding upstream Xidel's conformance claims; links to the upstream test suite |
| Xidel GitHub README | <https://github.com/benibela/xidel> | Project summary and relationship to Internet Tools |
| Upstream tests | <https://github.com/deep-soft/xidel> (`tests/`) | Converted local test corpus and expected-output fixtures |

The homepage's language links were also followed as background references:

- [XPath 3.1](https://www.w3.org/TR/xpath-31/)
- [XQuery 3.1](https://www.w3.org/TR/xquery-31/)
- [JSONiq specification](https://www.jsoniq.org/docs/JSONiqExtensionToXQuery/html-single/index.html)
- [XPath/XQuery data model](https://www.w3.org/TR/xpath-datamodel-31/#types-hierarchy)
- [XQuery wikibook](https://en.wikibooks.org/wiki/XQuery)
- [Internet Tools XPath/XQuery library documentation](https://www.benibela.de/documentation/internettools/xquery.TXQueryEngine.html)

The XQuery library page is linked from the homepage and readme; this Rust
project does not reproduce that Pascal API. It is listed here for readers who
want to inspect the original engine's internals.

## What is reflected in this documentation

- The **homepage** supplied the feature overview, the main workflow examples
  and the distinction between XPath/XQuery, CSS, pattern and multipage modes.
- The **readme** supplied the command-line model, grouping/batch explanation,
  input/output format descriptions, HTTP request semantics and Xidel language
  extensions.
- The **function list** supplied the broad function taxonomy. The
  [rxidel function reference](../user/functions.md) only lists functions
  implemented by this Rust codebase; it was checked against the built-in
  dispatch in [`src/xpath/functions.rs`](../../src/xpath/functions.rs).
- The **pattern reference** supplied the conceptual model and advanced
  commands. The Rust engine implements a documented subset; the user guide
  identifies which commands are present and which are not.
- The **multipage reference** supplied the action model and error matching
  syntax. The Rust implementation and its current subset are described in the
  [multipage guide](../user/multipage.md).
- The **FAQ and caveats** were used for the [FAQ page](../user/faq.md), with
  behavior adjusted where this implementation differs (for example, global
  assignment output and pattern-binding syntax).
- The **upstream tests** were converted by
  [`tools/convert_upstream_tests.py`](../../tools/convert_upstream_tests.py)
  into the Rust suite described in [Testing](testing.md). The corpus snapshot
  and license note are in
  [`tests/upstream_corpus/README.md`](../../tests/upstream_corpus/README.md).

## Upstream versus rxidel

The official pages describe the Pascal Xidel application, including its full
function library, advanced pattern language, multipage actions, download
bundles and historical release notes. This repository documents **rxidel**:
the CLI, query language subset and feature behavior implemented in Rust.

As a result, the documentation deliberately calls out where the Rust
implementation stops:

- unsupported or partial query features (full windows, complete schema types,
  full XPath 2/XQuery 1 semantics);
- advanced pattern/multipage commands that are not present;
- compatibility-only command-line options that are currently no-ops;
- the difference between upstream XQTS results and this project's converted
  upstream-fixture measurement, which currently matches all 534 fixtures.

Where the upstream documentation describes a behavior that the Rust
implementation intentionally matches, the user guide uses the same concepts
and terminology (expression kinds, patterns, pages, requests, follows,
variables and output formats). Where it differs, the [compatibility
guide](compatibility.md) and the relevant user page say so explicitly.

## Not used

The homepage's download links, screenshots, contact/mailing-list links and
online CGI service are not required to document the library. The Greasemonkey
web-scraper userscript linked from the page is an upstream authoring aid and is
not part of this project. External standards pages are linked rather than
mirrored.

## Upstream license and attribution

The official Xidel project describes its source as GPLv3+ and credits Benito
van der Zander. The Rust implementation is distributed under
GPL-3.0-or-later as well; see [`COPYING`](../../COPYING). Upstream test data
and fixtures copied into this repository retain the project license and
provenance note in [`tests/upstream_corpus/README.md`](../../tests/upstream_corpus/README.md).

[Back to documentation index](../README.md)
