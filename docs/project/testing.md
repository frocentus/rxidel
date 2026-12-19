# Testing

[Documentation index](../README.md) · [Project guide](README.md) · [Overview](overview.md) · [Compatibility](compatibility.md)

The repository tests the CLI in several complementary layers:

1. hand-written CLI integration tests that describe intended behavior directly;
2. documentation-contract tests that exercise examples from the guides, verify
   Markdown links/reachability and run the documented HTTP behavior against a
   loopback server;
3. regression tests derived from the upstream issue tracker;
4. converted upstream Xidel shell tests that measure compatibility against
   real expected-output fixtures.

All layers run under `cargo test`. This page explains what they cover, how the
upstream conversion works and how to maintain the known-gap lists.

## Running tests

```sh
# Everything
cargo test

# Only the hand-written CLI tests
cargo test --test cli

# Documentation examples and local HTTP contracts
cargo test --test docs_examples
cargo test --test docs_links
cargo test --test http_local

# Upstream issue regressions
cargo test --test upstream_issues

# Only the converted upstream suite, with the summary printed
cargo test --test upstream_compat -- --nocapture

# A single hand-written test
cargo test --test cli pattern_template_and_named_variables
```

A normal run compiles the library and binaries, executes 0 unit tests (the
application packages have no separate `#[cfg(test)]` modules at present), and
runs 89 test functions:

| Test target | Functions | Purpose |
| --- | ---: | --- |
| `tests/cli.rs` | 17 | Core CLI behavior |
| `tests/docs_examples.rs` | 15 | Examples and contracts from the guides |
| `tests/docs_links.rs` | 1 | Markdown links, anchors and docs reachability |
| `tests/http_local.rs` | 3 | Loopback HTTP/follow/form/cookie tests |
| `tests/stage2_language.rs` | 5 | Group by, typeswitch, namespaces/prologs, version modes and selected functions |
| `tests/stage3_features.rs` | 5 | Timeout/retry/skip, CA trust, indentation width, in-place writes and stdin POST/method |
| `tests/stage4_features.rs` | 18 | Pattern semantics/commands including matched-text spans, multipage include/loops/HTTP options, file-module raw bytes and paths |
| `tests/stage5_standards.rs` | 16 | Exact decimals, formatting, duration arithmetic, window bindings, UCA helpers, standard/Xidel helpers and optional XSD/XSLT modules |
| `tests/upstream_issues.rs` | 1 | Regression checks from upstream issue triage |
| `tests/upstream_compat.rs` | 2 | Converted upstream corpus and report |
| `tests/xml_security.rs` | 6 | XML entity, DTD, size-limit and constructor hardening |

The compatibility test has two functions:

- `upstream_inventory_is_consistent` checks that cases/fixtures exist, IDs and
  class counts are consistent, and the known-gap counts match the generated
  case data.
- `upstream_compatibility` executes every case (local, network and file-module),
  compares stdout with its fixture, lists unexpected failures and now-passing
  known gaps, and writes the Markdown report.

The current baseline is:

| Class | Cases | Exact matches | Compatibility | Known gaps |
| --- | ---: | ---: | ---: | ---: |
| Local | 462 | 462 | 100.00% | 0 |
| Network | 37 | 37 | 100.00% | 0 |
| File module | 35 | 35 | 100.00% | 0 |
| **Overall** | **534** | **534** | **100.00%** | **0** |

The W3C QT3 suite is a separate, opt-in conformance measurement. It is not run
by `cargo test` because the test data is not part of this repository. See the
[QT3 harness](conformance.md) for the command, its explicit skip policy and
the current two-test-set baseline.

All 534 cases are executed; **0 unexpected active failures** remain. The report
is written to `target/upstream-compat-report.md` and contains per-class
summaries plus every known-gap reason.

## Hand-written CLI tests

[`tests/cli.rs`](../../tests/cli.rs) spawns the built binary with
`std::process::Command`, provides stdin and arguments directly (no shell
quoting), and checks stdout/exit status. Temporary files use
`CARGO_TARGET_TMPDIR`, so tests do not depend on a writable system temp
directory.

Covered areas include:

- `--version` and `--help` output;
- XPath extraction and CSS selectors;
- the `css()` extension function and CSS follows;
- pattern templates and named variables;
- JSON input and JSONiq/JSON access;
- FLWOR, string/sequence built-ins;
- XQuery constructors and a prolog;
- entity handling differences between XQuery and XPath;
- structured output formats;
- local follow links;
- piped stdin and expression-from-stdin;
- module loading and relative imports;
- multipage templates;
- JSON output modes, JSON null representations and node indentation;
- CLI exit codes and missing inputs;
- a local file-module round trip.

These tests are intentionally behavioral and small. They are the place to add
a test for a new CLI feature or bug fix independent of the upstream corpus.

[`tests/stage2_language.rs`](../../tests/stage2_language.rs) is the focused
regression suite for the Stage 2 language work: FLWOR `group by`, `typeswitch`
and sequence-type tests, namespace-aware XML queries and constructors, static
context/prolog declarations, version/extension modes and the selected standard
functions.

[`tests/stage3_features.rs`](../../tests/stage3_features.rs) is the focused
suite for the Stage 3 workflow work. It starts a small thread-per-connection
loopback server for timeout/retry/skip and POST/method-stdin tests, a rustls
loopback TLS server using the certificate fixtures under
[`tests/fixtures/tls/`](../../tests/fixtures/tls/), and checks output-width and
in-place file behavior. TLS tests use the CA certificate and key fixtures
checked into that directory; no external network access is needed. The rustls
server is a test-only dev-dependency.

[`tests/stage4_features.rs`](../../tests/stage4_features.rs) covers the Stage 4
pattern, multipage and file-module work: class-token matching, attribute marker
contexts, pattern mismatch errors, `t:s`/`t:match-text`/`t:element`,
multipage variable/loop/include/JSON-page behavior, page headers and POST values
plus CLI HTTP inheritance, raw byte preservation, append/offset writes,
date-time subtraction and path helpers.

## Documentation-driven tests

### `docs_examples.rs`

[`tests/docs_examples.rs`](../../tests/docs_examples.rs) turns examples and
explicit contracts from the user guide into executable tests. It covers:

- input sources and formats (text, JSON/JSON-strict, XML/XML-strict, DTD
  entities, stdin expressions, HTML `tbody` behavior);
- `XIDEL_OPTIONS`, `.xq` query files with relative module imports,
  `--module-path`, `--variable` from the environment and `--follow-file -`;
- documented XPath axes/operators and the `/` vs `!` deduplication caveat;
- XQuery switch/arrow/extended strings/quantified expressions/closures/function
  references/maps/arrays/computed constructors;
- JSON access, array expansion, JSONiq/unified constructor differences,
  parse-json null models and JSON literal/dot-notation restrictions;
- CSS `:not`/`:has`/attribute/`:nth-child` selectors and the optional node
  argument to `css()`;
- pattern labels, `--default-variable-name`, `--hide-variable-names`,
  `t:optional`, `t:if`, `t:condition`, shorthand markers, loops, quantifiers and
  the documented pattern-mismatch error;
- multipage action selection, variables, loops, conditionals, try/catch, calls,
  template-file stdin and `x:call-action`/`x:has-action`;
- follow grouping, dedupe, `--allow-repetitions`, `--follow-level`, trailing
  crawl, downloads, request objects, `_follow` and `form()`;
- all output formats and the documented label/filter/separator/annotation
  options;
- Xidel helper functions (`extract`, `join`, `x:integer`, `outer-xml`,
  `match`, `x:request`) and file-module text/binary/list/copy/move/delete
  operations;
- compatibility-only options being accepted without breaking a command.

These tests run against the same built binary and fixtures as the CLI tests.
They are intentionally grouped by documentation theme so a failing test points
at the guide section whose contract changed.

### `docs_links.rs`

[`tests/docs_links.rs`](../../tests/docs_links.rs) parses the Markdown files
under `docs/` (plus the README files), ignores fenced code blocks, and checks
that:

- every relative link target exists;
- every local `#anchor` matches a heading slug or explicit `<a id="...">`;
- every documentation page below `docs/` is reachable from
  `docs/README.md` through local Markdown links.

It has no network dependency and catches documentation drift when pages are
renamed or moved.

### `http_local.rs`

[`tests/http_local.rs`](../../tests/http_local.rs) starts a small loopback HTTP
server in the test process. The server provides fixed routes for HTML pages,
JSON, forms, echo (method/body/headers/User-Agent), cookies, redirects, a 404
response and a download. Tests use it to verify documented behavior without
external network access:

- `$url`, `$host`, `$path`, `$raw` and `$headers` page globals;
- following links, page deduplication, repetitions, crawl and follow levels;
- redirect handling and final URLs;
- JSON response access;
- POST data, custom headers, User-Agent and multipart `-F` fields;
- command-line headers and Cookie headers applied to followed requests;
- form collection, overrides and form submission;
- `--error-handling` accepting a 404 response;
- `--download`;
- cookie persistence across a follow and `x:request()` calls;
- Netscape HTTP Cookie File saving (including `#HttpOnly_`) and loading;
- `x:request()` response objects and `--print-received-headers`.

The upstream network cases remain in the compatibility inventory and are not
run because they depend on live external services. The HTTP test server is
deliberately simpler than a production server (fixed routes, one request per
connection) but exercises the CLI's real request pipeline.

### `upstream_issues.rs`

[`tests/upstream_issues.rs`](../../tests/upstream_issues.rs) contains focused
regressions derived from the open issue tracker of the original project. The
first covers issue #124: duplicate HTML/XML attributes must not make
`contains(@attr, ...)` fail in XPath mode. The decision record for all open
issues is in the [upstream issue triage](upstream-issues.md).

## Converted upstream suite

### Corpus

[`tests/upstream_corpus/`](../../tests/upstream_corpus/) contains the upstream
input data and expected-output fixtures. The provenance is recorded in
[`tests/upstream_corpus/README.md`](../../tests/upstream_corpus/README.md).
The upstream shell runner scripts themselves are not included; their
invocations were converted to case data.

The converted corpus snapshot comes from upstream commit
`601e6b239a84b73e833302044db467013110b738` of the Xidel tests used while
building this documentation. The case IDs and expected fixtures are described
in [`tests/support/upstream_cases.rs`](../../tests/support/upstream_cases.rs).

### Case data

`tools/convert_upstream_tests.py` parses the two upstream scripts and emits a
Rust `Case` table:

```rust
pub struct Case {
    pub id: &'static str,       // stable converted id, e.g. T0037 or F001
    pub name: &'static str,     // fixture name, e.g. "jsonmode/standard"
    pub suite: &'static str,    // "tests.sh" or "tests-file-module.sh"
    pub class: CaseClass,       // Local, Network or FileModule
    pub args: &'static [&'static str],
    pub env: &'static [(&'static str, &'static str)],
    pub stdin: StdinSpec,       // none, literal echo text or file
    pub known_gap: Option<&'static str>,
}
```

The converter reproduces the shell mechanics needed to replay the tests:

- strips shell comments outside quotes;
- groups multi-line quoted arguments;
- handles leading `VAR=value` assignments and `export` state;
- splits `echo ... | tests/test.sh ...` pipes into literal stdin;
- turns `< tests/data2.json` into a stdin file spec;
- expands the file-module script's `$dir`, `$ARGS` and similar variables;
- treats tests with an actual HTTP(S) resource as `Network`.

The generated file is committed. Running the tests does **not** require
Python, an upstream clone or shell scripts.

### Comparison semantics

The harness intentionally mirrors `tests/test.sh`:

- compare normalized stdout byte-for-byte with the fixture;
- strip CR before LF (and trailing CR) like `diff --strip-trailing-cr`;
- ignore stderr and exit status when deciding whether a fixture matches;
- run from the corpus root so relative paths (`tests/a.xml`, `tests/data2.json`)
  work unchanged;
- apply the case's environment, pipe text as stdin and feed file redirections;
- drop `XIDEL_OPTIONS` from the child environment so the runner is
  reproducible.

The process result is still captured for diagnostics. For a matching case, a
nonzero exit status does not make the case fail — matching the upstream
runner, which compares only stdout.

### Classes

| Class | Count | Behavior |
| --- | ---: | --- |
| Local | 462 | Executed against fixtures |
| Network | 37 | Executed against a loopback HTTP mock; URLs and URL-bearing expected values are rewritten to that mock |
| FileModule | 35 | Executed in a temporary workspace; `/tmp/xidel/file/test` paths, TEMP/TMP, separators and current-directory expectations are adapted portably |

The network mock reproduces the portions of `xidelecho.php` and
`xidelecho.pl` used by the cases, plus small HTML fixture pages for the
`example.org` and `google.de` requests. No external network access is
required. The file-module cases preserve the upstream test order so that
`file:init` and the subsequent stateful file operations work as intended.
Platform-specific outputs in the separator, temp-directory and current-directory
cases are generated for the host platform. All three known-gap lists are now
empty arrays; the files remain so that a future regression or newly found
difference can be classified explicitly.

The converter also unescapes shell-escaped `$` inside double-quoted test
arguments (for example `\$temp`), because Python's `shlex` preserves the
backslash while a POSIX shell does not.

### Known gaps

Three JSON files map case IDs to an expected fixture name and a reason:

- [`tools/known_gaps.json`](../../tools/known_gaps.json) — local cases (currently
  empty);
- [`tools/known_gaps_network.json`](../../tools/known_gaps_network.json) — network
  cases (currently empty);
- [`tools/known_gaps_file_module.json`](../../tools/known_gaps_file_module.json) —
  file-module cases (currently empty).

The generator verifies that each ID/name pair still matches and that an entry
is in the file for its case class. The runner checks that known cases still
fail. This gives two useful properties:

- the compatibility percentages include known failures instead of hiding them;
- a fixed gap is detected as an unexpected pass, forcing the known-gap list to
  be updated rather than silently drifting.

There are currently no known gaps in any class: all 534 cases match exactly.
The lists are kept as empty JSON arrays so that a later regression is reported
as an active failure rather than hidden. The Stage 1–4 fixes are all covered
by fixtures in this baseline.

The runner writes the report with all case IDs, statuses and reasons. The
inventory test hard-codes the current baseline counts (534 total; 462 local,
37 network, 35 file-module; 0 known gaps in every class); update those constants
when the corpus or known-gap list changes.

## Updating the suite

### Refresh upstream cases

```sh
git clone https://github.com/deep-soft/xidel.git .xidel-upstream
python tools/convert_upstream_tests.py --upstream .xidel-upstream
```

This writes [`tests/support/upstream_cases.rs`](../../tests/support/upstream_cases.rs)
and reports totals. If the upstream corpus changed, refresh
`tests/upstream_corpus/tests` from the new upstream `tests` directory (keeping
input data and `output/` fixtures, excluding top-level shell scripts), then
update the inventory counts in the tests. The corpus README records the
snapshot commit.

The generator checks that every generated case has a matching fixture and that
every known-gap ID exists, has the expected fixture name and is in the file for
its class. It fails loudly on drift. Use `--known-gaps-network` and
`--known-gaps-file-module` if the files are stored outside their default
locations.

### Fix a known gap

1. Implement/fix the behavior.
2. Run the compatibility test. If the fixture now passes, the test reports a
   "known gap ... now passes" failure by design.
3. Remove the corresponding entry from the appropriate `tools/known_gaps*.json`
   file.
4. Regenerate `tests/support/upstream_cases.rs`.
5. Update the inventory counts in `tests/upstream_compat.rs` (known-gap counts
   and active counts) and the documentation baselines.
6. Re-run all tests.

### Add a hand-written test

Add a function to [`tests/cli.rs`](../../tests/cli.rs) using the existing
`run`, `run_with_stdin`, `stdout` and `stderr` helpers. Tests should assert the
observable CLI contract: arguments, stdin, stdout, stderr where relevant, exit
status, and generated files. Use `tmp_dir()` for filesystem fixtures; it
places directories under Cargo's target temporary directory rather than a
global temp path.

When the behavior is demonstrated in the user or project guides, prefer adding
or extending a themed test in [`tests/docs_examples.rs`](../../tests/docs_examples.rs)
as well. When adding, renaming or moving documentation pages, update the links
and run `cargo test --test docs_links`. If the test pins behavior discussed in
an upstream issue, add it to
[`tests/upstream_issues.rs`](../../tests/upstream_issues.rs) and update the
[issue triage](upstream-issues.md).

## Test runtime and environment

The compatibility suite starts one process per case, so it is deliberately
sequential and runs in a few seconds on a development machine. It uses the
locally built test binary, the committed fixture corpus and a loopback HTTP
mock. File-module cases use a temporary workspace under Cargo's target
directory and are removed afterward. External network access is not required
for the default test run.

Useful debugging techniques:

- run with `--nocapture` to print the compatibility summary;
- inspect `target/upstream-compat-report.md` for active failure details;
- run a single CLI test by name;
- temporarily filter cases in the generated runner or use a local copy, but
  remember to regenerate rather than hand-edit the generated file.

## Related pages

- [Compatibility](compatibility.md)
- [Architecture](architecture.md)
- [Development](development.md)
- [Upstream sources](upstream-sources.md)

[Back to documentation index](../README.md)
