# Development

[Documentation index](../README.md) · [Project guide](README.md) · [Overview](overview.md) · [Testing](testing.md)

This guide is for building, extending and maintaining the Rust implementation.

## Prerequisites

- A recent stable Rust toolchain with Cargo (the project uses edition 2021).
- A C compiler/linker for native dependencies.
- On Linux, OpenSSL development headers/libraries are needed by the
  `native-tls` backend.
- On Windows and macOS, the platform TLS libraries are used.
- Python 3 is optional and only needed to regenerate upstream case data; it is
  not needed to build or test the project.

The original Pascal implementation is not required to build or run tests.

## Build and check

```sh
# Fast development build
cargo build

# Release build (optimized, thin LTO, stripped)
cargo build --release

# Type-check without linking
cargo check

# Run tests
cargo test
```

Binaries:

- `target/debug/rxidel` or `target/release/rxidel`
- `target/debug/xidel` or `target/release/xidel`

Both binaries call the same entry point in [`src/app.rs`](../../src/app.rs).
`cargo install --path .` installs both names.

## Dependencies

The project favors a small set of widely used crates:

| Dependency | Use |
| --- | --- |
| `html5ever`, `markup5ever_rcdom` | HTML5 tree construction and DOM traversal |
| `quick-xml` | Strict/tolerant XML parsing and event handling |
| `reqwest` (blocking, native-tls) | HTTP(S), redirects, cookies, multipart, proxies, TLS |
| `cookie_store` | RFC 6265 cookie matching/store shared with `reqwest`; Netscape cookie file import/export |
| `url` | URL resolution and percent/form encoding |
| `serde`, `serde_json` | JSON parsing/serialization and ordered objects |
| `regex` | XPath regex functions and CSS/pattern support |
| `encoding_rs` | Charset detection and decoding |
| `chrono` | Current date/time helpers |
| `rustls` (dev-dependency) | Loopback TLS server in [`tests/stage3_features.rs`](../../tests/stage3_features.rs); not linked into the CLI |

Application code contains no `unsafe` blocks. Some dependencies use native
code or unsafe internally.

## Source layout

| Area | Files | Notes |
| --- | --- | --- |
| CLI | [`src/cli.rs`](../../src/cli.rs) | Option parser, help text, groups, `XIDEL_OPTIONS` |
| Program model | [`src/program.rs`](../../src/program.rs) | Work items, processing contexts, groups as actions/data sources, follow children, siblings |
| Engine | [`src/engine.rs`](../../src/engine.rs) | Context execution, yielded pages, follow, groups, multipage dispatch |
| Runtime | [`src/runtime.rs`](../../src/runtime.rs) | Globals, modules, HTTP loading, page parsing/globals |
| DOM | [`src/dom.rs`](../../src/dom.rs) | Arena documents, HTML/XML parsers, serializers |
| Values | [`src/value.rs`](../../src/value.rs) | `Item`, sequences, JSON conversion, comparisons |
| Query engine | [`src/xpath/`](../../src/xpath/) | Lexer/parser/AST/evaluator/built-ins |
| CSS | [`src/css.rs`](../../src/css.rs) | Selector parser/matcher |
| Patterns | [`src/pattern.rs`](../../src/pattern.rs) | Pattern parser/matcher and `match()` |
| Multipage | [`src/multipage.rs`](../../src/multipage.rs) | Action parser/interpreter |
| HTTP | [`src/http.rs`](../../src/http.rs) | Request execution, headers, cookies, decoding |
| Output | [`src/output.rs`](../../src/output.rs) | Renderers for all output formats |
| Tests | [`tests/`](../../tests) | CLI/docs/HTTP/issue-regression tests, upstream compatibility runner, corpus |
| Conversion tools | [`tools/`](../../tools) | Upstream test conversion script and known gaps |

For a design-level explanation, see [Architecture](architecture.md).

## Development workflow

1. Identify whether the change affects a testable CLI contract. Add or update a
   focused test in [`tests/cli.rs`](../../tests/cli.rs); for behavior shown in
   the guides, add/extend a test in
   [`tests/docs_examples.rs`](../../tests/docs_examples.rs).
2. Make the change in the narrowest module.
3. Run `cargo check` and the focused test.
4. When documentation pages or examples change, run
   `cargo test --test docs_links` and the relevant docs-example tests.
5. Run `cargo test` to ensure the HTTP and upstream compatibility baselines did
   not regress.
6. If you fixed a known gap, update the matching file among
   [`tools/known_gaps.json`](../../tools/known_gaps.json),
   [`tools/known_gaps_network.json`](../../tools/known_gaps_network.json) and
   [`tools/known_gaps_file_module.json`](../../tools/known_gaps_file_module.json),
   regenerate cases, and update inventory/baseline counts.
7. Update user/project documentation when behavior or options change.
8. Use `cargo fmt` for edited Rust files if you want consistent formatting;
   the generated `tests/support/upstream_cases.rs` is produced by the converter
   and should be regenerated rather than hand-edited.

## Extending the implementation

### Adding a built-in function

1. Add the function name to the appropriate `match` in
   [`src/xpath/functions.rs`](../../src/xpath/functions.rs) (or to the
   prefix-specific helper for `xs:`, `math:`, `map:`, `array:`, `jn:`, `file:`
   or `x:` functions).
2. If the function must be discoverable through `function-lookup`, update
   `is_known_builtin` or the named-function checks.
3. Use the existing helper functions (`s_arg`, `int_arg`, `first`,
   `singleton_map`, `array_arg`, `callback_call`, `XError`, ...) for consistent
   coercion and error codes.
4. Add behavioral tests and list the function in the
   [function reference](../user/functions.md).

### Adding a CLI option

1. Add the option arm in the long/short option parser in
   [`src/cli.rs`](../../src/cli.rs).
2. Decide whether it is sticky/modifier behavior or a global output/runtime
   setting; the existing code uses helper predicates such as
   `future_has_extract`/`future_has_follow` for modifiers.
3. Update `help_text()`.
4. Add an entry to the [CLI reference](../user/reference.md).
5. If it is a compatibility alias that is not implemented yet, add it to the
   [compatibility-only list](../user/reference.md#compatibility-only-options)
   rather than silently pretending it works.

### Adding an input format

Add a variant to `InputFormat` in [`src/dom.rs`](../../src/dom.rs), parse it in
`InputFormat::parse`, implement detection/parsing in `runtime.rs`, and update
the input-format documentation in the user guide and CLI reference.

### Adding an output format

Add a variant to `OutputFormat` in [`src/output.rs`](../../src/output.rs),
implement a renderer, and route it in `render()`. Document its structure and
examples in [Output and variables](../user/output.md). Machine-readable wrapped
formats should preserve record events and assignment names.

### Extending patterns or multipage templates

Pattern and multipage controls are structured matches in
[`src/pattern.rs`](../../src/pattern.rs) and
[`src/multipage.rs`](../../src/multipage.rs). Add a parser branch, an execution
branch and tests. Check both the direct `-e`/`--template-file` path and the
`match()` / `x:call-action()` entry points where applicable.

### Changing the upstream test corpus

Use the conversion workflow in [Testing](testing.md#updating-the-suite):

```sh
git clone https://github.com/deep-soft/xidel.git .xidel-upstream
python tools/convert_upstream_tests.py --upstream .xidel-upstream
```

The converter validates fixtures, known-gap ID/name pairs and the known-gap
class. Refresh the corpus files separately if upstream data changed, then
update the baseline counts in
[`tests/upstream_compat.rs`](../../tests/upstream_compat.rs), the README and
compatibility docs.

## Debugging

- `--verbose` enables extra diagnostics.
- Remove `--silent` to see follow/HTTP warnings on stderr.
- `--print-received-headers` shows response headers while debugging requests.
- `RUST_BACKTRACE=1 cargo test ...` enables backtraces for test failures.
- Run a single compatibility case by inspecting the generated case
  `tests/support/upstream_cases.rs`; the case ID/name and arguments are visible
  in the report if a case fails.
- For parser errors, the CLI reports the expression and offset; the generated
  parser error messages are usually the fastest route to an unsupported syntax
  path.

## Release checklist

- `cargo check` and `cargo test` pass.
- `cargo build --release` succeeds.
- Compatibility report baseline is unchanged or documented.
- New/changed features are reflected in the user guide and reference.
- Known gaps and inventory counts are current.
- The release binaries are updated (`rxidel`, `xidel`).
- [COPYING](../../COPYING) and package license metadata remain intact
  (GPL-3.0-or-later).

## License and upstream attribution

The project is licensed GPL-3.0-or-later. The original Xidel and Internet
Tools sources are by Benito van der Zander; the official documentation and
upstream test fixtures are used as behavioral references. Test data
provenance is recorded in
[`tests/upstream_corpus/README.md`](../../tests/upstream_corpus/README.md).

[Back to documentation index](../README.md)
