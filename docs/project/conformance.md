# W3C QT3 conformance harness

[Documentation index](../README.md) · [Project guide](README.md) · [Testing](testing.md)

`tools/run_qt3.py` runs self-contained tests from the
[W3C QT3 test suite](https://github.com/w3c/qt3tests). It is an opt-in
baseline, not a claim of full XPath/XQuery conformance.

## Running

The suite is downloaded into ignored `target/` storage. Only the catalog and
selected test-set XML files are fetched; tests needing external source
documents or schemas are skipped.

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
error assertions and boolean combinations of those checks.

Tests are **skipped and counted separately** when they need:

- schemas or schema-aware behaviour,
- source documents, collections, external variables or parameters,
- runtime features not enabled in this build, or
- assertion kinds not yet implemented (currently `assert-type` and other
  type/serialization checks).

This makes the denominator honest while the harness grows. A skipped test is
never reported as passed.

## Current 19-test-set baseline

Measured on 2026-12-19 against the GNU debug build with 19 self-contained
function test sets, the ones passed by `--test-set` in the command above:

| Scope | Passed | Failed | Skipped | Total |
| --- | ---: | ---: | ---: | ---: |
| 19 selected sets | 1119 | 1 | 378 | 1498 |

Of the 1120 executed cases, 1119 pass. The single failure is
`fn-string-join-27`: rxidel intentionally keeps Xidel's implicit conversion of
non-string items in two-argument `string-join()`, while strict W3C rules require
`XPTY0004`. Legacy-only spec-version cases are skipped separately. The 378 skips
include 151 `assert-type` assertions
the harness cannot yet evaluate, 105 source-document environments, 80
external-parameter environments and dependencies such as UCA fallback,
higher-order functions and schema validation. This subset is not representative
of the whole QT3 suite and must not be quoted as a global score. The generated
Markdown and JSON reports contain every skip reason and failure query/output.
The measurement is a snapshot of the W3C repository's `master` at that date;
`--download` is not version-pinned. Use a local checkout for a longer-lived
comparison and record its revision with any reported numbers.

## What the skipped cases mean

A skipped case is **unmeasured**: it is neither a pass nor a known rxidel
defect. The harness deliberately does not guess at unsupported test
environments or assertions. Of the 378 skipped cases:

| Reason | Cases | What is missing |
| --- | ---: | --- |
| `assert-type` | 151 | Harness cannot evaluate static/runtime type assertions yet |
| environment `source` | 105 | Harness does not load source documents/collections into test environments |
| environment `param` | 80 | Harness does not bind external query parameters/variables |
| `advanced-uca-fallback` | 14 | rxidel does not implement advanced UCA collation fallback |
| `assert-deep-eq` | 8 | Harness comparison layer does not implement this assertion kind |
| `higherOrderFunctions` feature dependency | 7 | Conservatively gated by the harness; rxidel already supports many higher-order functions, so these are not evidence of an engine gap |
| environment `schema` | 6 | Harness has no schema-aware query environment; the optional XSD validator does not provide static schema typing |
| `unicode-version:7.0` | 2 | Exact Unicode-version-specific behaviour is not declared |
| legacy-only spec version | 2 | Only XPath 1.0/XQuery 1.0 cases, skipped instead of being misclassified in modern mode |
| `schemaValidation` feature dependency | 2 | No schema-aware XPath/XQuery validation mode |
| assertion `assert` | 1 | Assertion kind is not implemented by the harness |

Grouped by cause, **358** are gated by the harness or its conservative
dependency list (160 assertion kinds, 191 environment features, 7
higher-order-function dependencies), and **20** reflect engine/dependency
limits (14 advanced UCA fallback, 2 Unicode-version specific, 2 schema-aware
validation, 2 legacy-only modes). Enabling `assert-type`, source documents and
external parameters is therefore primarily harness work that would turn
currently unmeasured cases into real pass/fail evidence.

## Current implementation status

The standards milestones added exact arbitrary-precision decimal arithmetic,
formatting improvements, day/time duration arithmetic, widened window
bindings, supported collation modes, collection/module APIs, pattern
`matched-text()` spans, optional XSD-validated and XSLT-transformed queries,
and many XPath/XQuery 3.1 and Xidel helpers. The optional modules rely on their
upstream crates' limits: XSD 1.0 defaults and partial XSLT 3.0. The next harness
improvement should add `assert-type` and more environment kinds before
expanding the set selection, so that the pass rate becomes increasingly
meaningful.

[Back to documentation index](../README.md)
