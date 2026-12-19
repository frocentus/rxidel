# W3C QT3 conformance harness

[Documentation index](../README.md) · [Project guide](README.md) · [Testing](testing.md)

`tools/run_qt3.py` runs self-contained tests from the
[W3C QT3 test suite](https://github.com/w3c/qt3tests). It is an opt-in
baseline, not a claim of full XPath/XQuery conformance.

## Running

The suite is downloaded into ignored `target/` storage. Only the catalog and
selected test-set XML files plus their referenced source/schema data are
fetched; tests needing schema-aware query environments or unsupported engine
features are skipped.

```sh
python tools/run_qt3.py \
  --download target/qt3tests \
  --test-set fn-abs \
  --test-set fn-string-length \
  --test-set fn-concat \
  --test-set fn-empty \
  --test-set fn-exists \
  --test-set fn-boolean \
  --test-set fn-not \
  --test-set fn-true \
  --test-set fn-false \
  --test-set fn-lower-case \
  --test-set fn-upper-case \
  --test-set fn-substring \
  --test-set fn-contains \
  --test-set fn-starts-with \
  --test-set fn-ends-with \
  --test-set fn-string-join \
  --test-set fn-round \
  --test-set fn-floor \
  --test-set fn-ceiling \
  --candidate target/verify-gnu/debug/rxidel.exe \
  --output-dir target/qt3-conformance
```

For a complete local checkout, clone the QT3 repository into `target/qt3tests`
and pass `--suite target/qt3tests` instead of `--download`.

The runner uses the catalog's test-set list, resolves named environments,
honours XPath/XQuery spec dependencies and runs each query through the CLI.
It evaluates `assert-true`, `assert-false`, `assert-empty`,
`assert-string-value`, `assert-eq` (via an in-engine `deep-equal` comparison),
`assert-deep-eq`, `assert-type` (as an `instance of` query), free `assert`
expressions with `$result` bound, error assertions and boolean combinations of
those checks. Each sub-assertion is checked by its own candidate invocation.

Source documents (single context document), external parameters, higher-order
function dependencies, legacy-only XQuery 1.0 declarations, UCA fallback
features, schema environments and Unicode-version dependencies all run in the
runner. Schema environments are validated with `x:validate-xsd()`; the engine
records the resolved schema type for each element and exposes basic
schema-aware string typing to `string-length()`. None of the selected 1498
cases is skipped.

## Current 19-test-set baseline

Measured on 2026-12-19 against the GNU debug build with 19 self-contained
function test sets, the ones passed by `--test-set` in the command above:

| Scope | Passed | Failed | Skipped | Total |
| --- | ---: | ---: | ---: | ---: |
| 19 selected sets | 1493 | 5 | 0 | 1498 |

All 1498 cases are executed; 1493 pass. The five failures are:

| Case | Actual | Expected / assessment |
| --- | --- | --- |
| `fn-lower-case:fn-lower-case-19` | `false` | Unicode 7.0 mapping for U+037F differs from the Rust Unicode tables |
| `fn-round:K-RoundFunc-2` | `1` | `XPST0017`: XQuery 1.0 does not allow the two-argument `round` |
| `fn-string-join:fn-string-join-27` | `12345` | `XPTY0004` in strict W3C mode; intentional Xidel conversion extension |
| `fn-string-join:K-StringJoinFunc-1` | `"a string"` | `XPST0017` in XQuery 1.0; intentional Xidel one-argument extension |
| `fn-upper-case:fn-upper-case-19` | `false` | Unicode 7.0 mapping for U+03FF differs from the Rust Unicode tables |

The two string-join differences preserve original Xidel behaviour. The other
three failures are two Unicode-version-specific mappings and legacy `round`
arity. This subset is not representative of the whole QT3 suite and must not
be quoted as a global score. The generated Markdown and JSON reports contain
every failure query/output.
The measurement is a snapshot of the W3C repository's `master` at that date;
`--download` is not version-pinned. Use a local checkout for a longer-lived
comparison and record its revision with any reported numbers.

## Previously skipped cases

The last 24 skips were turned into real executions rather than pass credits.
The 14 UCA fallback cases all pass after adding primary accent folding,
`alternate=blanked` and `FOCH0004` for `numeric=yes`. The six schema
environments and two `schemaValidation` dependencies now pass with
schema-annotated source documents. Both Unicode-7.0 case-mapping tests execute
and expose two mapping differences between Unicode 7.0 and the current Rust
Unicode tables. Thus 22 of the last 24 pass and two become visible failures.
No case is silently treated as passing. The earlier closure-context failure
was fixed in the path evaluator and is covered by a Rust regression test.

## Current implementation status

The standards milestones added exact arbitrary-precision decimal arithmetic,
formatting improvements, day/time duration arithmetic, widened window
bindings, supported collation modes, collection/module APIs, pattern
`matched-text()` spans, optional XSD-validated and XSLT-transformed queries,
and many XPath/XQuery 3.1 and Xidel helpers. Validation now also records
per-element schema types for the source document and provides schema-aware
string conversion/whitespace handling used by `string-length()`. This is a
focused schema-aware layer, not a full PSVI/XPath schema conformance module.
The optional modules rely on their upstream crates' limits: XSD 1.0 defaults
and partial XSLT 3.0. The harness now executes every case in these 19 sets.
Remaining work is Unicode-version mappings and legacy-mode arity.

[Back to documentation index](../README.md)
