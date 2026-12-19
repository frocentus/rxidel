# rxidel

A Rust reimplementation of [Xidel](https://github.com/deep-soft/xidel): a command-line tool to download and extract data from HTML, XML and JSON pages using XPath/XQuery, JSONiq, CSS selectors and pattern templates.

The package builds two identical binaries:

* `rxidel` — the primary binary
* `xidel` — a compatibility-name alias

## Documentation

Start with the [documentation index](docs/README.md).

* [User guide](docs/user/README.md) — installation, inputs, query languages, following, grouping, HTTP, output, multipage templates, function reference, CLI reference and FAQ.
* [Project guide](docs/project/README.md) — architecture, compatibility measurement, testing, development workflow, the upstream documentation map, the [open-issue triage](docs/project/upstream-issues.md) and the [feature roadmap](docs/project/roadmap.md).
* [Testing](docs/project/testing.md) — how the converted upstream suite is run; the generated report is written to `target/upstream-compat-report.md` (534 / 534 fixtures match at the current baseline, all 462 local fixtures pass).

## Features

### Inputs

* HTTP/HTTPS URLs, local files, `file://` URLs, stdin (`-`), and literal XML/HTML/JSON passed on the command line.
* Automatic input format detection (`auto`) plus explicit `html`, `xml`, `xml-strict`, `json`, `json-strict` and `text`.
* HTML5 parsing (via html5ever) and a namespace-aware XML parser (via quick-xml) with internal DTD entity support.
* Automatic stdin handling: piped data is used as an input when no input was named, and `-e -` / `--extract-file -` read the expression from stdin.
* Character set detection from BOMs, HTTP headers, XML declarations, HTML meta tags and UTF-8 validity (with a Windows-1252 fallback).

### Query languages

* **XPath 3.x / XQuery 3.x** — paths and axes, predicates, functions, FLWOR (`for`/`let`/`where`/`group by`/`order by`/`count`/`return`), `if`, `switch`, `typeswitch`, quantified expressions, sequence and range operators, simple map (`!`), arrow expressions, direct and computed node constructors, maps, arrays and lookups, inline functions, prolog variables/functions and module imports, expression `try`/`catch` and pattern destructuring. Tumbling and sliding windows evaluate start/end conditions, `at` positions and the window variable. Namespace-aware name tests/constructors, `declare default element namespace`, base URI/context item/boundary-space declarations and version/extension modes are supported.
* **Selected standard 3.1 helpers** — `map:find()`, `array:for-each-pair()` and `unparsed-text-available()`, in addition to the broader map/array/string/document function subset.
* **Xidel extensions** — bare assignments (`name := value`), `extract()`, `join()`, `css()`, `eval()`, `outer-xml()`/`inner-html()` and the `x:`/`pxp:` family, dynamic array calls such as `$json()`, dot-property access on JSON, XQuery-style entity references in XQuery/auto mode, and JSONiq object/array literals.
* **JSONiq / JSON modes** — `standard`, `jsoniq`, `unified` (default) and `deprecated`, including their differing object/array/null semantics.
* **CSS selectors** — type, class, ID, attribute operators, combinators, structural pseudo-classes (`:nth-child`, `:not`, `:has`, ...), form-state pseudo-classes and selector lists.
* **Pattern templates** — `{expression}` markers, named markers/shorthand `{$name}`, repeats (`+`, `*`, `?`, `{n,m}`), `t:if`, `t:loop`, `t:read`, `t:s`, `t:match-text`, `t:element`, `t:optional`, class-token matching and attribute-value marker context.
* **Multipage templates** — `<action>`/`<actions>`, `<page>`/`<json>`, `<pattern>`/`<template>`, `<loop>` (list and condition loops), `<variable>` (text and `value`), `<include>`, `<header>`, `<s>`, `<choose>`, `<if>`, `<call>`, wildcard `<try>`/`<catch>`, request-object page URLs, template actions, CLI HTTP-option inheritance and `x:call-action()`/`x:has-action()`.
* **XQuery modules** — `--module [prefix=]file`, `--module-path`, `import module ... at ...`, namespace-prefix aliases and relative module imports.
* **File module** — raw-byte-preserving text reads, text/binary writes, append/offset operations, line handling, listing, copy/move/delete and date/path helpers. All 35 upstream file-module cases match.

### Fetching and following

* `-f` / `--follow` with expression, CSS, or pattern selectors; follows links, resource attributes, forms, request objects and `_follow` variables.
* Page de-duplication (`--allow-repetitions` to disable), depth limits (`--follow-level`), and recursive crawling when a pipeline ends in a follow.
* HTTP POST data (`-d`), multipart forms (`-F`), custom methods (`-X`), headers (`-H`), user agent, proxy, cookies (`--load-cookies`/`--save-cookies`), TLS verification toggle and redirect handling.
* Request timeout (`--timeout SECONDS`), bounded `--error-handling` retry/accept/skip/abort rules, and custom CA trust through `--ca-certificate`/`--ca-directory` (including request objects and `x:request()`).
* Downloading followed/input data (`--download`).

### Output

* `adhoc` (default), `xml`, `html`, `xml-wrapped` and `json-wrapped` formats, plus shell export formats `bash` and `cmd`.
* Xidel-compatible variable assignment output, template grouping, mixed per-page/per-extraction output, JSON formatting and indentation.
* `--output-node-format` (`text`, `xml`, `html`), `--output-node-indent[=N]`, `--output-separator`, `--output-header`, `--output-footer`, `--output-declaration`, `--print-type-annotations`, `--hide-variable-names` and `--default-variable-name`. Some additional compatibility options are accepted without effect; see the [CLI reference](docs/user/reference.md#compatibility-only-options).
* `--in-place` rewrites local input files with the rendered output while URL inputs are rejected and synthetic records still go to stdout.

## Build

A recent stable Rust toolchain is required (developed with Rust 1.100).

```sh
cargo build --release
# binaries:
#   target/release/rxidel
#   target/release/xidel
```

Run the test suite:

```sh
cargo test
```

The run includes hand-written CLI tests, Stage 2 language tests, Stage 3
HTTP/CLI/output tests, Stage 4 pattern/template/file-module tests,
documentation-example tests, Markdown link/anchor checks, loopback HTTP/TLS
contract tests (POST, forms, cookies, timeout, retry, CA trust, redirects,
downloads), upstream-issue regression checks and the converted upstream
compatibility suite. See
[Testing](docs/project/testing.md) for the test-by-test overview.

## Upstream compatibility test suite

The upstream project's shell test cases have been converted into Rust test
data and a Rust test harness:

* `tests/tests.sh` and `tests/tests-file-module.sh` invoked by the original
  runner are parsed into 534 structured cases by
  `tools/convert_upstream_tests.py`. The generated Rust data lives in
  `tests/support/upstream_cases.rs`.
* Input documents and expected stdout fixtures from the upstream repository
  are kept under `tests/upstream_corpus/` (see its README for provenance).
* `tests/upstream_compat.rs` executes all 534 cases against the compiled
  binary. It reproduces the shell runner's comparison semantics: stdout is
  compared with the fixture, CRLF is ignored, stderr and exit status are
  ignored, and stdin pipes/redirections and environment assignments are
  reproduced. Network cases are redirected to a loopback HTTP mock; file-module
  cases run in a temporary workspace with portable path substitutions.
* Known-gap lists are maintained per class in `tools/known_gaps.json`,
  `tools/known_gaps_network.json` and `tools/known_gaps_file_module.json`; all
  three are currently empty arrays. Every case is still run, so the suite
  measures real compatibility rather than only the passing subset.

```sh
cargo test --test upstream_compat -- --nocapture
```

The run prints a summary and writes `target/upstream-compat-report.md`. The
current baseline is **534 / 534 fixtures matching overall (100.00%)**:
**462 / 462 (100.00%) local**, **37 / 37 (100.00%) network** and
**35 / 35 (100.00%) file-module**, with 0 known gaps and 0 unexpected active
failures. A known gap that starts matching is reported as fixed and fails the
test until it is removed from the appropriate list; an active case that
regresses also fails the test.

To regenerate the case data from a new upstream checkout:

```sh
git clone https://github.com/deep-soft/xidel.git .xidel-upstream
python tools/convert_upstream_tests.py --upstream .xidel-upstream
```

The corpus under `tests/upstream_corpus/tests` must then be refreshed from the
new `tests/` directory (top-level shell scripts excluded), and the inventory
counts in `tests/upstream_compat.rs` updated.

## Examples

```sh
# XPath extraction from a web page
xidel https://example.org --extract //title

# CSS selectors
xidel page.html --css 'div.content > p'

# Follow links, then extract titles
xidel page.html -f //a -e //title

# Crawl recursively (trailing follow repeats the previous extract)
xidel start.html -e //title -f '//a[@class="next"]'

# JSON input and JSONiq-style access
xidel data.json -e '($json).items'
xidel api.json -e 'for $x in ($json).items?* return ($x).name'

# XQuery with a prolog and constructed output
xidel --xquery 'declare variable $n := 3; <ul>{for $i in 1 to $n return <li>{$i}</li>}</ul>'

# Pattern/template extraction
xidel page.html -e '<li class="item"><a href="{$link:=@href}">{title:=.}</a></li>+'

# JSON output
xidel page.html -e '<a>{.}</a>*' --output-format json-wrapped

# Piped JSON
cat data.json | xidel -e 'count(($json).items?*)'

# Modules
xidel --module utils=utils.xqm -e 'utils:answer()'

# Multipage action template
xidel --template-action local --template-file actions.xml --xquery '"result:" || $res'
```

Run `xidel --help` for the option reference.

## Architecture

| Module | Responsibility |
| --- | --- |
| `src/cli.rs` | Xidel-style argument parsing, grouping and sticky options |
| `src/program.rs` | Work-item normalization and batch construction |
| `src/engine.rs` | Page-centric pipeline execution, extraction, following, downloads |
| `src/runtime.rs` | Globals, variables, pages, modules, input fetching |
| `src/dom.rs` | Arena DOM, HTML/XML parsing, serialization, XPath string values |
| `src/value.rs` | XDM/JSONiq values, comparisons, JSON conversion |
| `src/xpath/` | Lexer, AST, recursive-descent parser, evaluator and built-in library |
| `src/css.rs` | CSS selector parser and matcher |
| `src/pattern.rs` | Pattern/template parser and matcher |
| `src/multipage.rs` | Multipage action interpreter |
| `src/output.rs` | adhoc/XML/HTML/JSON/bash/cmd serializers |
| `src/http.rs` | HTTP client, multipart forms and body decoding |

## Compatibility notes

This is a from-scratch Rust implementation focused on practical Xidel
compatibility. The core CLI, extraction modes, follow engine, modules,
multipage templates, HTTP features and output formats are implemented and
covered by tests. The [compatibility guide](docs/project/compatibility.md)
records the measured baseline: all **534 / 534** upstream fixtures across the
local, network and file-module classes match exactly, with no known gaps.

Some highly specialized corners of upstream Xidel are intentionally not
complete:

* Full W3C XPath 3.1/XQuery 3.1 conformance (XML Schema types and validation,
  every optional function, full window semantics and XQuery update semantics).
* Complete type-annotation fidelity beyond the measured explicit constructors.
* Some DTD, processing-instruction and HTML serialization edge cases.
* Grouping/follow ordering combinations not covered by the converted
  fixtures.
* Some deeper multipage action/request-object edge cases.
* JSON-mode approximations beyond the measured fixtures, and the full XML
  Schema date/time/duration type system beyond the implemented constructors,
  arithmetic, formatting and timezone helpers.
* Full XPath 2.0/XQuery 1.0 semantics behind the version modes, and standard
  functions such as `json-to-xml`/`xml-to-json` and collection APIs.
* Raw/binary POST-file bodies, dynamic `--download` destinations, general
  output key-order/color styling.

A direct differential run against Xidel 0.9.8 closed the previously documented
gaps around pattern controls (`t:switch`, `t:else`, `t:siblings`, `t:meta`,
template namespaces), named variables in follow patterns, multipage literal
values, multipart `form()` requests, `x:clear-log()`, UTF-16 I/O, piped
`read()`, compact JSON, `--print-variables final`, `--strict-type-checking`,
`--no-extended-json` and `--xmlns`. A second pass also closed the confirmed
0.9.8 gaps for `analyze-string`, `normalize-unicode`, `format-dateTime`,
`adjust-dateTime-to-timezone`, date plus year-month duration arithmetic,
window `start at`/`end at` bindings and general inter-request `--wait`.


Unknown options fail explicitly. Options listed as compatibility-only in the
[CLI reference](docs/user/reference.md#compatibility-only-options) are accepted
but may currently have no effect. The user and project documentation is the
authoritative reference for this Rust implementation.

## License

GPL-3.0-or-later, matching upstream Xidel. See [COPYING](COPYING).
