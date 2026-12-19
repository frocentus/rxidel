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

## Baseline run: 2026-12-19

Reference: Xidel 0.9.8, sha256 `0d7929623a8d6e3a…`.
Candidate: optimized GNU build of commit `6f9010c`, sha256
`f20c36579abd6fca…`, Windows 11 / Python 3.12.10.

### Broad upstream check

`--suite upstream --repeats 5 --warmups 1 --bootstrap-rounds 1000`

| Metric | Result |
| --- | ---: |
| Upstream local cases inspected | 462 |
| Comparable and timed | **325** |
| Excluded: different stdout | 102 |
| Excluded: different exit codes | 34 |
| Excluded: side-effectful case | 1 |
| Sum of per-case medians, reference | 13,114.53 ms |
| Sum of per-case medians, candidate | 6,865.13 ms |
| Aggregate speed-up | **1.910×** |
| Geometric mean of per-case speed-ups | **1.910×** |
| Clear faster / slower / overlap | **318 / 0 / 7** |

No case with a clear confidence interval was slower. Typical per-case
medians were roughly 39–59 ms for the old binary and 23–31 ms for the new
binary. Since these are small microbenchmarks, this primarily demonstrates a
faster startup/CLI path, not a general 1.9× engine speed-up.

### Larger workloads

`--suite workloads --repeats 9 --warmups 2 --bootstrap-rounds 2000`

All 11 workloads passed the identical-output preflight.

| ID | Workload | Reference median | Candidate median | Speed-up |
| --- | --- | ---: | ---: | ---: |
| W001 | startup-basic | 38.97 ms | 20.60 ms | 1.891× |
| W002 | xml-parse-select (12,000 items) | 137.40 ms | 98.12 ms | 1.400× |
| W003 | xml-filter-xpath | 150.79 ms | 90.38 ms | 1.669× |
| W004 | html-parse-large (8,000 rows) | 76.30 ms | 63.00 ms | 1.211× |
| W005 | json-parse-large (10,000 records) | 74.42 ms | 104.55 ms | **0.712×** |
| W006 | pattern-large-html | 161.65 ms | 111.84 ms | 1.445× |
| W007 | follow-local-120 | 56.36 ms | 34.80 ms | 1.620× |
| W008 | transform-serialize | 74.33 ms | 38.14 ms | 1.949× |
| W009 | xml-serialize-large | 157.28 ms | 101.01 ms | 1.557× |
| W010 | flwor-sort-6000 | 52.83 ms | 27.01 ms | 1.956× |
| W011 | regex-loop-3000 | 48.81 ms | 125.83 ms | **0.388×** |

Sum of medians: **1,029.14 ms → 815.28 ms**, aggregate **1.262×**.
Geometric mean: **1.316×**. Clear verdicts: **9 faster, 2 slower,
0 overlap**.

The benchmark deliberately leaves the two slower engine workloads visible:
large JSON traversal (`W005`) and a regex-heavy loop (`W011`). They are
candidate optimization targets and should be rechecked with more repeats
before attributing a cause.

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
  The baseline numbers above are the reviewed snapshot for the listed commit,
  binary hashes and machine; they are not a portable performance guarantee.
