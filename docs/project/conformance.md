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
  --test-set fn-abs --test-set fn-string-length --test-set fn-concat \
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

## Initial baseline

Measured on 2026-12-19 against the GNU debug build with 19 self-contained
function test sets (`fn-abs`, `fn-string-length`, `fn-concat`, `fn-empty`,
`fn-exists`, `fn-boolean`, `fn-not`, `fn-true`, `fn-false`, `fn-lower-case`,
`fn-upper-case`, `fn-substring`, `fn-contains`, `fn-starts-with`,
`fn-ends-with`, `fn-string-join`, `fn-round`, `fn-floor`, `fn-ceiling`):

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

## Current implementation status

The standards milestones added exact arbitrary-precision decimal arithmetic,
formatting improvements, day/time duration arithmetic, widened window
bindings, supported collation modes, collection/module APIs, optional
XSD-validated and XSLT-transformed queries, and many 3.1/Xidel helpers. The
optional modules rely on their upstream crates' limits: XSD 1.0 defaults and
partial XSLT 3.0. The next harness improvement should add `assert-type` and
more environment kinds before expanding the set selection, so that the pass
rate becomes increasingly meaningful.

[Back to documentation index](../README.md)
