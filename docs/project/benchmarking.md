# Performance comparison: reference Xidel vs rxidel

[Documentation index](../README.md) · [Project guide](README.md) · [Testing](testing.md)

`tools/benchmark_reference.py` measures the old reference executable
(`reference/xidel-0.9.8.win32/xidel.exe`) against the current rxidel build. It
is separate from the output-compatibility runner: timing is only meaningful
after a case has passed the identical-output preflight.

## Running

```sh
# Always benchmark an optimized candidate, never a debug build.
cargo build --release

# Broad check over all read-only, comparable upstream cases.
python tools/benchmark_reference.py \
  --suite upstream --repeats 5 --warmups 1 \
  --output-dir target/reference-benchmark/upstream

# Larger end-to-end workloads: XML/HTML/JSON parsing, XPath,
# serialization, transform, pattern, follow and loops.
python tools/benchmark_reference.py \
  --suite workloads --repeats 9 --warmups 2 \
  --output-dir target/reference-benchmark/workloads

# Targeted noise check for a suspicious workload.
python tools/benchmark_reference.py \
  --suite workloads --cases W005,W011 --repeats 21 --warmups 3 \
  --output-dir target/reference-benchmark/recheck
```

Use `--candidate PATH` if the optimized binary lives in a custom target
directory (for example the GNU test build used on this machine:
`target/verify-gnu/release/rxidel.exe`). Reference and candidate must be
different files. A candidate missing from disk is an error; the script never
falls back to an unoptimized or stale build.

Generated reports, JSON metadata and CSV files record executable and output
paths relative to the project root with portable `/` separators. They do not
embed user-specific home directories or absolute Windows/macOS/Linux paths.

## Measurement protocol

- **Sequential execution only.** No benchmark run overlaps another process
  intended to consume CPU; parallel comparison is used for correctness work,
  not for timing.
- **Stable workspaces.** The corpus and generated workload files are prepared
  once per executable. Side-effectful upstream cases (file writes, downloads,
  cookies, in-place edits, `system()`) are excluded. Generated workloads use
  read-only inputs.
- **Fair preflight.** Each case runs once with both binaries. It is timed only
  when both exit 0 without timeout and produce identical stdout after CRLF/LF
  normalization. This deliberately excludes cases with known 0.9.8 semantic
  differences, even if both happen to exit 0.
- **Warmup.** Each executable is warmed on every case before samples are
  recorded; warmup samples do not enter the statistics.
- **Alternating order.** The reference/candidate order flips for each case and
  each repeat, so startup, cache and thermal drift do not systematically favor
  one side.
- **Integrity check during timing.** Every measured sample must still exit 0
  and reproduce the preflight stdout. A differing sample aborts the run rather
  than silently timing a broken invocation.
- **Raw data.** Every measured duration is stored in `benchmark-results.json`.
  `benchmark-cases.csv` is a flat table for spreadsheets.
- **Metrics.** Reports include mean, median, standard deviation, min/max, p10,
  p90 and p95 per executable, the ratio of medians (`old / new`; >1 means the
  new executable is faster), and a deterministic percentile-bootstrap 95%
  confidence interval for that ratio. `overlap` means the interval contains 1
  and is not a clear result.
- **Wall-clock scope.** Each sample includes process startup, argument parsing,
  reading, computation, output serialization and pipe capture. The broad
  upstream suite is therefore dominated by startup; use the larger workloads
  for engine-path comparisons.

## Baseline and optimization follow-up: 2026-12-19

Reference: Xidel 0.9.8, sha256 `0d7929623a8d6e3a…`.
The initial optimized candidate (sha256 `f20c36579abd6fca…`) showed two
regressions: large JSON traversal (`W005`, 0.712×) and the regex loop (`W011`,
0.388×). After profiling and the changes listed below, the candidate hash is
`e0f6b156327c98e8…`; Windows 11 / Python 3.12.10 was used for all runs.

### What was optimized

- **Regex cache:** `matches`, `replace` and `tokenize` previously rebuilt the
  `regex::Regex` for every call. A per-runtime cache keyed by pattern and flags
  (bounded to 256 entries) now reuses the compiled automaton. The pure FLWOR
  loop was already faster than the old binary; repeated regex compilation was
  the dominant cost.
- **Owned JSON lookup/member extraction:** lookup evaluation now consumes owned
  base sequences where possible instead of deep-cloning an array/object and
  then cloning every member again; `jn:members`/`jn:values` move their input
  items. Direct variable lookup avoids first cloning the complete `$json`
  context item.
- **JSON input conversion:** serde_json's tree is consumed by owned conversion
  helpers (moving strings/keys instead of cloning them), and the redundant
  per-page `item` clone for JSON is avoided; `Page::context_item()` derives the
  item from the stored JSON sequence on demand.

### Broad upstream check

`--suite upstream --repeats 3 --warmups 1 --bootstrap-rounds 1000`
(post-optimization binary):

| Metric | Result |
| --- | ---: |
| Upstream local cases inspected | 462 |
| Comparable and timed | **325** |
| Excluded: different stdout | 102 |
| Excluded: different exit codes | 34 |
| Excluded: side-effectful case | 1 |
| Sum of per-case medians, reference | 13,137.99 ms |
| Sum of per-case medians, candidate | 7,034.55 ms |
| Aggregate speed-up | **1.868×** |
| Geometric mean of per-case speed-ups | **1.872×** |
| Clear faster / slower / overlap | **317 / 0 / 8** |

No case with a clear confidence interval was slower. These small
microbenchmarks primarily measure the startup/CLI path, not general engine
speed-up.

### Larger workloads after optimization

`--suite workloads --repeats 9 --warmups 2 --bootstrap-rounds 2000`

All 11 workloads passed the identical-output preflight.

| ID | Workload | Reference median | Candidate median | Speed-up |
| --- | --- | ---: | ---: | ---: |
| W001 | startup-basic | 41.07 ms | 21.55 ms | 1.906× |
| W002 | xml-parse-select (12,000 items) | 141.63 ms | 100.28 ms | 1.412× |
| W003 | xml-filter-xpath | 149.12 ms | 92.33 ms | 1.615× |
| W004 | html-parse-large (8,000 rows) | 75.42 ms | 63.71 ms | 1.184× |
| W005 | json-parse-large (10,000 records) | 74.93 ms | 73.07 ms | 1.026× (CI overlap) |
| W006 | pattern-large-html | 159.58 ms | 111.11 ms | 1.436× |
| W007 | follow-local-120 | 54.18 ms | 35.11 ms | 1.543× |
| W008 | transform-serialize | 76.42 ms | 37.21 ms | 2.054× |
| W009 | xml-serialize-large | 157.25 ms | 102.40 ms | 1.536× |
| W010 | flwor-sort-6000 | 51.93 ms | 27.70 ms | 1.874× |
| W011 | regex-loop-3000 | 48.96 ms | 41.69 ms | 1.174× |

Sum of medians: **1,030.50 ms → 706.17 ms**, aggregate **1.459×**.
Geometric mean: **1.491×**. Clear verdicts: **10 faster, 0 slower,
1 overlap**. The JSON interval overlaps 1 in the nine-repeat run; it is no
longer a clear regression.

### Focused 21-repeat recheck

`--suite workloads --cases W005,W011 --repeats 21 --warmups 3`

| Case | Before optimization | After optimization | Reference | After speed-up (95% CI) |
| --- | ---: | ---: | ---: | --- |
| W005 JSON | 104.54 ms | **73.28 ms** | 75.82 ms | **1.035×** (1.018–1.048), faster |
| W011 Regex | 127.47 ms | **39.75 ms** | 48.08 ms | **1.210×** (1.115–1.275), faster |

Relative to the previous candidate, JSON processing time fell by about 30%
and the regex workload by about 69%. Both now have a confidence interval
entirely above 1, so the two confirmed regressions are resolved.

## Interpreting and extending

- Do not compare timings from the parallel differential runner; use this
  sequential tool for performance.
- Run the machine otherwise idle. Close CPU-heavy applications for lower
  variance; rerun suspicious cases with `--repeats 21` or more.
- Changes in output formatting affect how much data is written through the
  captured pipe and are part of the measured executable behavior.
- A workload is only accepted when both versions succeed identically. If a
  new workload is meant for performance but fails preflight, its exclusion
  reason is written to the report and JSON; fix the workload or treat it as a
  compatibility finding instead of timing it.
- Raw results are ignored build artifacts under `target/reference-benchmark/`.
  The numbers above are the reviewed snapshot for the listed binary hashes and
  machine; they are not a portable performance guarantee.
