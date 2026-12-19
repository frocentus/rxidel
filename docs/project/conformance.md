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
  --test-set fn-abs --test-set fn-string-length \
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

Measured on 2026-12-19 against the GNU debug build with the two sets above:

| Test set | Passed | Failed | Skipped |
| --- | ---: | ---: | ---: |
| `fn-abs` | 107 | 0 | 81 |
| `fn-string-length` | 30 | 0 | 6 |
| **Executed subset** | **137** | **0** | **87** |

The 224 catalogued cases include 87 skipped cases. All 137 executable cases
currently pass; 42 of the 87 skips are `assert-type` checks that the harness
does not yet evaluate, so the skipped cases remain a substantive gap. This
small subset is not representative of the whole QT3 suite and must not be
quoted as a global score. The generated Markdown and JSON reports contain every
skip reason and failure query/output.

## Current implementation status

The first standards milestone added exact arbitrary-precision decimal
arithmetic, formatting improvements, day/time duration arithmetic and
widening of window `previous`/`next` bindings. The next harness improvement
should add `assert-type` and more environment kinds before expanding the set
selection, so that the pass rate becomes increasingly meaningful.

[Back to documentation index](../README.md)
