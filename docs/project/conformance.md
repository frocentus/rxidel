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
runner. Schema elements are loaded as untyped source documents because rxidel
does not expose PSVI schema typing to XPath queries. None of the selected
1498 cases is skipped; schema-dependent tests that need typing fail visibly.

## Current 19-test-set baseline

Measured on 2026-12-19 against the GNU debug build with 19 self-contained
function test sets, the ones passed by `--test-set` in the command above:

| Scope | Passed | Failed | Skipped | Total |
| --- | ---: | ---: | ---: | ---: |
| 19 selected sets | 1489 | 9 | 0 | 1498 |

All 1498 cases are executed; 1489 pass. The nine failures are:

| Case | Actual | Expected / assessment |
| --- | --- | --- |
| `fn-boolean:context-item-1` | `false` | `XPDY0002`: a context item is absent inside the invoked closure |
| `fn-lower-case:fn-lower-case-19` | `false` | Unicode 7.0 mapping for U+037F differs from the Rust Unicode tables |
| `fn-round:K-RoundFunc-2` | `1` | `XPST0017`: XQuery 1.0 does not allow the two-argument `round` |
| `fn-string-length:fn-string-length-22` | `false` | Needs schema-typed QName source; untyped evaluation returns a different length |
| `fn-string-length:fn-string-length-23` | `55` | Expected `FOTY0012` from schema-aware element typing, absent without PSVI |
| `fn-string-length:fn-string-length-25` | `100` | Expected `XPTY0004` for a schema-typed numeric argument, absent without PSVI |
| `fn-string-join:fn-string-join-27` | `12345` | `XPTY0004` in strict W3C mode; intentional Xidel conversion extension |
| `fn-string-join:K-StringJoinFunc-1` | `"a string"` | `XPST0017` in XQuery 1.0; intentional Xidel one-argument extension |
| `fn-upper-case:fn-upper-case-19` | `false` | Unicode 7.0 mapping for U+03FF differs from the Rust Unicode tables |

The two string-join differences preserve original Xidel behaviour. The other
seven failures are real engine gaps: closure context absence, legacy `round`
arity, schema-aware `string-length` typing and two Unicode-version-specific
case mappings. This subset is not representative of the whole QT3 suite and
must not be quoted as a global score. The generated Markdown and JSON reports
contain every failure query/output.
The measurement is a snapshot of the W3C repository's `master` at that date;
`--download` is not version-pinned. Use a local checkout for a longer-lived
comparison and record its revision with any reported numbers.

## Previously skipped cases

The last 24 skips were turned into real executions rather than pass credits.
The 14 UCA fallback cases all pass after adding primary accent folding,
`alternate=blanked` and `FOCH0004` for `numeric=yes`. Of the six schema
environments, four `fn-not` cases and `fn-string-length-24` pass with the
untyped source document; the other three expose the lack of schema typing.
Both Unicode-7.0 case-mapping tests execute and expose two mapping differences
between Unicode 7.0 and the current Rust Unicode tables. Thus 19 of the 24 now
pass and five become visible failures among the nine above. No case is silently
treated as passing.

## Current implementation status

The standards milestones added exact arbitrary-precision decimal arithmetic,
formatting improvements, day/time duration arithmetic, widened window
bindings, supported collation modes, collection/module APIs, pattern
`matched-text()` spans, optional XSD-validated and XSLT-transformed queries,
and many XPath/XQuery 3.1 and Xidel helpers. The optional modules rely on their
upstream crates' limits: XSD 1.0 defaults and partial XSLT 3.0. The harness now
executes every case in these 19 sets. Remaining work is engine semantics
(schema-aware XPath/XQuery typing, Unicode-version mappings, closure context
absence and legacy-mode arity), not harness gating.

[Back to documentation index](../README.md)
