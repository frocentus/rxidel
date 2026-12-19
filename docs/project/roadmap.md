# Feature roadmap

[Documentation index](../README.md) · [Project guide](README.md) · [Compatibility](compatibility.md) · [Upstream issue triage](upstream-issues.md)

This document is a planning aid for closing the remaining functional gaps between
`rxidel` and the original Xidel CLI. It is not a commitment or a release
schedule. It was prepared on **2026-12-19** from the current compatibility
report, the known-gap lists, the user/project guides, the upstream readme and
function catalog, and the open upstream issue tracker. Stages 0, 1, 2, 3 and 4
were completed on 2026-12-19; the measured baseline and stage outcomes are
recorded below.

## Baseline after Stage 4 and the network follow-up

| Measure | Current value |
| --- | ---: |
| Converted upstream cases | 534 |
| Local upstream cases | 462 |
| Exact local matches | **462 / 462 (100.00%)** |
| Known local gaps | 0 |
| Network cases executed against loopback mock | 37 |
| Exact network matches | **37 / 37 (100.00%)** |
| Known network gaps | 0 |
| File-module cases executed in temporary workspace | 35 |
| Exact file-module matches | **35 / 35 (100.00%)** |
| Known file-module gaps | 0 |
| Overall exact matches | **534 / 534 (100.00%)** |
| Total known gaps | **0** |
| Unexpected active failures | 0 |
| Open items on `benibela/xidel` at the issue audit | 26 (24 issues, 2 PRs) |

All three known-gap lists are empty and all 534 converted fixtures match
exactly.
Stage 1 additionally fixed the file-module `read-binary` case (F022) through
the new expression-level `try`/`catch` support. Stage 2 added focused
language-version and namespace tests in `tests/stage2_language.rs` without
changing these converted-fixture counts. Stage 3 added
`tests/stage3_features.rs` and fixed four network fixtures (T0433, T0435,
T0441 and T0452), improving the network result to 22/37. Stage 4 added
[`tests/stage4_features.rs`](../../tests/stage4_features.rs), closed all 11
file-module cases and fixed network cases T0080, T0456 and T0457, raising the
network result to 25/37 and the overall result to 522/534. A follow-up
reassessment of the remaining 12 network cases closed all of them: T0436,
T0438–T0440 and T0446–T0447 (request identity and bracket-scoped HTTP
options), T0442–T0445 (extended-string expansion in request fields) and
T0454–T0455 (upstream-compatible multipart serialization), plus final-newline
handling for node values. The network result is now 37/37 and the overall
result 534/534. The issue triage separately records upstream feature requests,
build/platform issues and documentation questions.

Already addressed and therefore not repeated as roadmap items: Netscape HTTP
Cookie File import/export, cookie propagation through follows and `x:request`,
header/body/User-Agent inheritance on follows, 404 acceptance via
`--error-handling`, a loopback HTTP test server, the Stage 1 closes of all local
fixtures (grouping/follow ordering, JSON-mode coercion, `try`/`catch`, pattern
destructuring, type annotations, DTD/PI handling and multipage `t:read`), and
the Stage 2 language work (group by, typeswitch, namespace resolution,
version/extension modes, prolog/static-context declarations and selected
standard functions), plus the Stage 3 HTTP/CLI/output work (request timeout,
bounded retry rules, TLS trust configuration, `--in-place`, configurable
indentation width and the four network-gap fixes for empty `--post`, `--post -`
and `--method -`), plus the Stage 4 pattern/template/file-module work (class
tokens and attribute marker context, the selected `t:*` commands, multipage
include/header/json/loops/request objects and wildcard catch rules, all 35
file-module cases and the three network-gap fixes T0080, T0456 and T0457), plus
the network follow-up (request-identity deduplication, bracket-scoped HTTP
options, extended-string request fields, deterministic multipart serialization
and node-aware final-newline handling).

## How to read the estimates

- Effort is in focused **person-days (d)** for one developer familiar with the
  codebase. Ranges are rough, about ±50%, and include implementation, tests and
  documentation updates. Large unknown areas are called out explicitly.
- **Value** is for a user who wants a practical drop-in replacement for the
  common Xidel command-line workflows:
  - **High**: common scripts, data extraction or file/HTTP workflows.
  - **Medium**: a meaningful but narrower user segment or a significant
    standards capability.
  - **Low**: niche functionality, polish, or long-tail standards conformance.
- Recommendations are split into stages. P1/P2/P3 are relative priorities, not
  deadlines.

## Recommended sequence at a glance

| Stage | Goal | Broad estimate |
| --- | --- | --- |
| 0 | **Completed 2026-12-19:** make the 72 previously unexecuted upstream cases runnable and publish a real baseline | 4–7 person-days |
| 1 | **Completed 2026-12-19:** eliminate all 28 known local compatibility gaps | 3–6 weeks |
| 2 | **Completed 2026-12-19:** close high-value XPath/XQuery language gaps | 4–8 weeks |
| 3 | **Completed 2026-12-19:** close high-value HTTP, CLI and output gaps | 4–8 weeks |
| 4 | **Completed 2026-12-19:** close template, file-module and extension-function gaps | 4–8 weeks |
| 5 | Long-tail standards and optional features | Months; optional |

Stage 0 exposed 19 network gaps (multipage HTTP error catch, empty/stdin/
extended-string `--post`, grouping/POST state, multipart serialization and
request-object page URLs) and 12 file-module gaps (date/time arithmetic,
encoding, `file:append`, FLWOR precedence, try/catch, write offsets and Windows
path APIs). Stage 1 closed all local gaps and one of those file-module gaps
(F022, `file/read-binary`). Stage 3 fixed four network gaps: empty `--post`
(T0433, T0435), `--post -` reading stdin (T0441) and `--method -` reading stdin
(T0452). Stage 4 fixed the multipage error-catch and request-object cases
(T0080, T0456 and T0457) and the remaining 11 file-module cases. The remaining
12 network cases were reassessed after Stage 4 and fixed by the network
follow-up (request identity, bracket-scoped options, extended-string request
fields, multipart serialization and node-aware final line breaks), leaving no
known gaps.

Stages 2, 3 and 4 are complete: the P2 language items are covered by
[`tests/stage2_language.rs`](../../tests/stage2_language.rs), the selected
HTTP/CLI/output work by [`tests/stage3_features.rs`](../../tests/stage3_features.rs)
and the pattern/template/file-module work by
[`tests/stage4_features.rs`](../../tests/stage4_features.rs). Stage 5 is a
strategic choice rather than ordinary parity work.

## 1. Stage 1 outcome (local compatibility)

Stage 1 closed all 28 local known gaps:

- grouping, bracket-group and follow/sibling ordering (10 fixtures);
- JSON-mode effective-boolean and object/array string-value semantics (7);
- expression-level XQuery `try`/`catch` and numeric error serialization (2);
- XQuery pattern destructuring in `let`/`for` (3);
- explicit `xs:int`/`xs:float`/`xs:untypedAtomic` type-annotation output (2);
- DTD/entity and processing-instruction parser/serializer edge cases (3);
- multipage `<t:read source="...">` captures (1).

All 462 local fixtures now match exactly and
[`tools/known_gaps.json`](../../tools/known_gaps.json) is empty. Stage 2 then
addressed the planned language gaps; the remaining gaps are listed at the end
of section 2 and in the later sections.

## 2. Stage 2 outcome and remaining language gaps

Stage 2 implemented the planned P2 language work:

- FLWOR `group by` with multiple grouping variables, missing expression
  shorthand and merged non-grouping values;
- `typeswitch` with case/default variable bindings and sequence type tests;
- namespace-aware XML parsing, prefixed/default-element name tests,
  static-context prefix resolution and namespaced constructed elements;
- `xquery version` modes (`1.0`/`3.0`/`3.1`, plus `-xidel`/`-jsoniq`
  suffixes), versioned CLI aliases and the extension toggles
  `--no-extended-strings`, `--dot-notation`/`--no-dot-notation` and `--no-json`;
- prolog declarations for default function namespace, collation, base URI,
  context item, boundary-space, ordering, construction, copy-namespaces,
  options and decimal-formats, with base URI, context item and boundary-space
  behavior applied;
- selected standard helpers: `map:find()`, `array:for-each-pair()` and
  `unparsed-text-available()`.

The remaining language gaps are lower priority or require a separate
standards-conformance effort:

| Gap | Current state / evidence | Effort | Value | Recommendation |
| --- | --- | --- | --- | --- |
| Window clauses | The parser accepts `tumbling window`/`sliding window` syntax, but ignores start/end conditions and treats the window as a simple binding | 5–10 d | Low–Medium | **P3.** Current silent approximation is a correctness risk; either implement full tumbling/sliding semantics or reject the syntax explicitly until supported. |
| High-demand standard functions beyond the selected subset | `map:find`, `array:for-each-pair` and `unparsed-text-available` are implemented. `analyze-string`, `normalize-unicode`, `json-to-xml`/`xml-to-json`, collection APIs, date/time formatting and some type/validation helpers remain | 5–10 d for additional selected helpers; full library is much larger | Medium | **P3.** Add functions with real user demand first; do not promise complete W3C function coverage until a conformance harness exists. |
| Date/time and duration model | Constructors and extraction helpers exist, but timezone/duration arithmetic, formatting and the full `xs:date`/`xs:time`/`xs:dateTime`/`xs:duration` type model are missing | 5–10 d | Medium | **P3.** Useful, but avoid half-standard date arithmetic; a focused subset is more valuable than broad partial semantics. |
| Full W3C XPath/XQuery/QT3 conformance | The upstream readme reports high QT3 results for original Xidel in standards mode; `rxidel` does not claim any QT3 score | Months | Low for ordinary CLI use; High for standards users | **Stage 5, strategic.** Only commit after building a QT3 harness and deciding that standards conformance is a product goal. |

Related long-term omissions are XML Schema validation/schema-aware typing,
the full XQuery Update Facility, and exact legacy XPath 2.0/XQuery 1.0
semantics (the version modes control extensions and syntax, not the full
legacy language). These are outside the current compatibility target unless
the project decides to become a general XQuery processor.

## 3. Stage 4 outcome and remaining template/file-module/extension gaps

Stage 4 implemented the selected template and file-module work:

- all 11 file-module known gaps were closed, so all **35 / 35** upstream
  file-module cases now match; raw-byte text handling, append/offset writes,
  date-time subtraction and Windows path/URI formatting are covered by fixtures
  and [`tests/stage4_features.rs`](../../tests/stage4_features.rs);
- pattern matching now uses whitespace-token matching for `class`, attribute
  markers receive the matched attribute node as primary context (with the older
  element-relative form as fallback) and top-level pattern mismatches raise a
  `pattern matching failed` error;
- `t:s`, `t:match-text` and `t:element` are implemented; the advanced `t:switch`,
  `t:siblings`, `t:meta` policy and template namespace work remains below;
- multipage templates gained `<include>`, `<header>`, `<json>`,
  `<variable value="...">`, condition/test loops, wildcard HTTP catch rules,
  request-object page URLs and CLI HTTP-option inheritance;
- network cases T0080, T0456 and T0457 were fixed during Stage 4, raising the
  network result from 22/37 to 25/37 and the overall result to 522/534;
- the subsequent network reassessment fixed all 12 remaining network cases and
  the related node final-newline behavior, bringing the network result to
  37/37 and the overall result to 534/534.

Remaining lower-priority items:

| Gap | Current state / evidence | Effort | Value | Recommendation |
| --- | --- | --- | --- | --- |
| Remaining advanced pattern commands and policy tuning | `t:s`, `t:match-text` and `t:element` are implemented. `t:switch` (value and alternative forms), `t:siblings`, `t:meta` settings such as `attribute-matching`/`default-text-matching`/case sensitivity and template namespace tuning are not implemented | 4–8 d | Low–Medium | **P3.** Niche pattern behaviour; add when a concrete template needs it. |
| EXPath Binary Module | Not implemented; upstream issue #54 requests it and upstream has only a small subset implemented | 3–5 d | Low–Medium | **P3.** Useful for niche binary/bitwise workflows; not core Xidel extraction. |
| Xidel helper parity | `x:replace-nodes`/`x:transform-nodes` and richer `transform` semantics are missing; `transform` intentionally covers a simpler callback model | 2–4 d | Low–Medium | **P3.** Add only if node-rewriting workflows matter; do not duplicate full XQuery Update Facility here. |
| Multipart `form()` submission | `form()` produces `url`/`method`/`post` objects and marks multipart forms, but multipart file-part submission needs command-line `-F` rather than the generated request object | 2–4 d | Medium | **P3.** Complete request-object multipart generation for form-based upload workflows. |

## 4. Stage 3 outcome and remaining HTTP/CLI/output gaps

Stage 3 implemented the selected workflow items:

- `--timeout SECONDS` for total request time (fractional seconds; the connect
  timeout is capped by it), plus a `timeout` property for request objects and
  `x:request()`;
- `--error-handling` actions `accept`, `skip`, `abort`, `ignore` and bounded
  `retry` for HTTP status codes and transport failures (`-3` for timeouts,
  `-1` for other failures). Retry rules are limited to three retries (four
  attempts), use `--wait` as the delay and match `x` wildcards such as `5xx` or
  `xxx`;
- TLS trust configuration through `--ca-certificate` (PEM bundle or DER) and
  `--ca-directory` (`.pem`, `.crt`, `.cer` or `.der` files), while
  `--no-check-certificate` remains available;
- `--in-place` for local file inputs: records are grouped by original input
  path and written back there; URL inputs are rejected, and records without a
  file source go to stdout. A file that produces an output record with no
  events is rewritten as empty output;
- `--output-node-indent[=N]` with a default width of two spaces and an optional
  numeric width in the `=` form;
- empty `--post ""` sending a POST with an empty body, `--post -` reading the
  body from stdin and `--method -` reading/stripping the method from stdin.
  These changes close network cases T0433, T0435, T0441 and T0452.

Focused regression tests live in
[`tests/stage3_features.rs`](../../tests/stage3_features.rs); the HTTP
compatibility baseline improved from 18/37 to 22/37.

The remaining items are lower-priority extensions or larger design changes:

| Gap | Current state / evidence | Effort | Value | Recommendation |
| --- | --- | --- | --- | --- |
| Raw/binary POST bodies | Literal `-d` strings and multipart `-F` uploads work; there is no binary-file body option (issue #78) | 1–2 d | Medium | **P3.** Add an explicit raw-body option with a binary-safe file path. |
| Dynamic download destinations | `--download` takes a literal destination; expression-based per-target names (issue #113) are not implemented | 2–4 d | Medium | **P3.** Requires evaluating per-target expressions while preserving download state and deduplication. |
| Small HTTP behaviors | `--follow-exclude`/`--follow-include` are not generally applied; direct cookie export to stdout (issue #118) is absent; `--wait` is used only between retry attempts | 2–4 d | Low–Medium | **P3.** Fix follow filters first; cookie-to-stdout and general follow delays are conveniences. |
| Output encoding, key ordering and styling | `--output-encoding`, `--output-key-order`, color modes and `--printed-json-format` styling are inert; `--stdin-encoding` is inert too | 4–8 d combined | Low–Medium | **P3.** Prioritize output encoding and stable key ordering for consumers; color/JSON styling is cosmetic. |
| `read()` from piped stdin | CLI consumes non-interactive stdin eagerly as input/template data, so `read()` only works interactively | 2–4 d | Medium for streaming scripts | **P3.** Requires a deliberate stdin ownership model; avoid breaking the current input behavior. |
| Remaining inert compatibility flags | Strict-type checking, `--no-extended-json`, `--strict-namespaces`, `--print-variables`, `--xmlns`, debug/trace flags and follow filters are accepted but not effective | 3–6 d for selected flags; more if tied to type/static-context work | Low | **P3.** Only implement flags with a concrete workflow; document the rest as compatibility placeholders. |

## 5. Measurement and testing work

These items do not add user-facing functionality, but they make the plan
measurable and prevent regressions.

| Work | Why it matters | Effort | Value | Recommendation |
| --- | --- | --- | --- | --- |
| Port the 35 upstream file-module cases to a configurable temp directory | Completed in Stage 0 and closed in Stage 4. All 35 cases now run and match; [`tools/known_gaps_file_module.json`](../../tools/known_gaps_file_module.json) is empty. | 1–2 d | High | **Completed 2026-12-19.** |
| Port the 37 network cases to the loopback test server/mocks | Completed in Stage 0 and closed by the network follow-up. All 37 cases run over HTTP against the mock and match; [`tools/known_gaps_network.json`](../../tools/known_gaps_network.json) is empty. Stage 3 fixed four of the original 19 network gaps (T0433, T0435, T0441 and T0452); Stage 4 fixed T0080, T0456 and T0457; the follow-up fixed the remaining 12. HTTPS endpoints are normalized to the local HTTP mock; TLS-specific trust behavior is covered by the loopback TLS test in [`tests/stage3_features.rs`](../../tests/stage3_features.rs). | 3–5 d | High | **Completed 2026-12-19.** |
| Optional QT3/XQTS harness | Required before making any W3C conformance claim; setup cost is small compared with the query-engine work it would expose | 3–7 d initial setup | Medium | **Stage 5.** Only if standards conformance becomes a goal. |

## 6. Long-term and not recommended

The following are real differences from upstream Xidel or upstream requests, but
they should not displace the practical CLI work unless the product direction
changes:

- **XML Schema validation, schema-aware types, full XQuery Update Facility.**
  Months of work, low value for the typical extraction/follow/download use case.
- **Full W3C XPath/XQuery/QT3 conformance.** A separate product goal; require a
  measured harness and staged scope before committing.
- **Legacy XPath 2.0/XQuery 1.0 semantic modes.** Useful only if many old
  standards-mode XQuery scripts are a target; extension toggles and version
  declarations can be improved much sooner.
- **Full JSONiq conformance.** Upstream itself describes JSONiq as deprecated;
  the existing JSON access and mode support covers the practical workflows.
- **Xidelscript and the remote CGI/test service** (upstream issue #41). Separate
  JavaScript/website products, not part of the `rxidel` CLI.
- **ANSI color themes and detailed JSON/XML styling** (issue #127). Cosmetic;
  implement after correctness and compatibility work.
- **Old-platform TLS quirks** (issue #121), Android/Termux/macOS packaging
  requests (#75, #92, #122), and upstream Alpine/Alpine-openssl build failures
  (#115, #125). These are environment or distribution issues, not missing Rust
  CLI behavior.
- **Large-file streaming downloads.** The original also documented memory use
  for large downloads (issue #113); optimizing this is useful but not a
  compatibility gap.

## 7. Suggested next milestone

Stages 0, 1, 2, 3 and 4 are complete. The Stage 4 success criteria are met:

- the selected pattern, multipage and file-module features have focused tests
  in [`tests/stage4_features.rs`](../../tests/stage4_features.rs), plus converted
  fixtures for the network/file-module cases;
- the local upstream baseline remains 462/462 with zero known local gaps;
- the network baseline reaches 37/37 and the file-module baseline 35/35;
- the implemented options/features are exercised by tests;
- no new W3C conformance claim was made.

The network reassessment requested after Stage 4 is complete: all 12 remaining
network cases are fixed, so all **534 / 534** converted upstream fixtures match
and every known-gap list is empty. The next milestone is Stage 5, which is
optional and depends on product direction:

1. Revisit the remaining Stage 4/5 items listed above: `t:switch`/`t:siblings`/
   `t:meta` policies, EXPath Binary, Xidel node helpers and multipart `form()`
   uploads.
2. Consider the lower-priority workflow items in section 4 (raw/binary POST,
   dynamic download destinations, output encoding/key ordering, general
   `--wait` behaviour, stdin `read()` and the remaining inert compatibility
   flags).
3. Only start a QT3/XQTS conformance effort if the project decides to pursue
   standards conformance as a product goal.

[Back to documentation index](../README.md)
