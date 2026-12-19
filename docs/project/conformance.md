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

Tests are **skipped and counted separately** when they need:

- a schema-aware query environment,
- an engine feature that this build does not implement, or
- a Unicode/dependency capability that is not declared.

Source documents (single context document), external parameters, higher-order
function dependencies and legacy-only XQuery 1.0 declarations are active in the
runner. Assertion kinds and environment parameters no longer gate a test.

This makes the denominator honest while the harness grows. A skipped test is
never reported as passed.

## Current 19-test-set baseline

Measured on 2026-12-19 against the GNU debug build with 19 self-contained
function test sets, the ones passed by `--test-set` in the command above:

| Scope | Passed | Failed | Skipped | Total |
| --- | ---: | ---: | ---: | ---: |
| 19 selected sets | 1470 | 4 | 24 | 1498 |

Of the 1474 executed cases, 1470 pass. The four failures are:

| Case | Actual | Expected / assessment |
| --- | --- | --- |
| `fn-boolean:context-item-1` | `false` | `XPDY0002`: a context item is absent inside the invoked closure |
| `fn-round:K-RoundFunc-2` | `1` | `XPST0017`: XQuery 1.0 does not allow the two-argument `round` |
| `fn-string-join:fn-string-join-27` | `12345` | `XPTY0004` in strict W3C mode; intentional Xidel conversion extension |
| `fn-string-join:K-StringJoinFunc-1` | `"a string"` | `XPST0017` in XQuery 1.0; intentional Xidel one-argument extension |

The two string-join differences preserve original Xidel behaviour. The
context-item and legacy `round` failures are real engine gaps. This subset is
not representative of the whole QT3 suite and must not be quoted as a global
score. The generated Markdown and JSON reports contain every skip reason and
failure query/output.
The measurement is a snapshot of the W3C repository's `master` at that date;
`--download` is not version-pinned. Use a local checkout for a longer-lived
comparison and record its revision with any reported numbers.

## What the skipped cases mean

A skipped case is **unmeasured**: it is neither a pass nor a known rxidel
defect. The harness deliberately does not guess at unsupported test
environments or dependencies. Of the 24 skipped cases:

| Reason | Cases | What is missing |
| --- | ---: | --- |
| `advanced-uca-fallback` | 14 | rxidel does not implement advanced UCA collation fallback |
| environment `schema` | 6 | Harness has no schema-aware query environment with loaded schema/PSVI |
| `unicode-version:7.0` | 2 | Exact Unicode-version-specific behaviour is not declared |
| `schemaValidation` feature dependency | 2 | No schema-aware XPath/XQuery validation mode |

All 24 reflecting engine/dependency limits: 14 advanced UCA fallback, 6
schema-aware environments, 2 `schemaValidation` dependencies and 2 exact
Unicode-version dependencies. They remain unmeasured and are never counted as
passes. Harness gating was reduced from **358** cases to **0**; adding
schema-aware query support and advanced UCA fallback is now the limiting work.

## Current implementation status

The standards milestones added exact arbitrary-precision decimal arithmetic,
formatting improvements, day/time duration arithmetic, widened window
bindings, supported collation modes, collection/module APIs, pattern
`matched-text()` spans, optional XSD-validated and XSLT-transformed queries,
and many XPath/XQuery 3.1 and Xidel helpers. The optional modules rely on their
upstream crates' limits: XSD 1.0 defaults and partial XSLT 3.0. The harness now
executes assertion-type checks, source-document and external-parameter
environments, higher-order dependencies and legacy modes. Remaining skips need
schema-aware query support or additional engine semantics.

[Back to documentation index](../README.md)
