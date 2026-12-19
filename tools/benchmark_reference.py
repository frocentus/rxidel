#!/usr/bin/env python3
"""Repeatable wall-clock benchmark: reference Xidel versus current rxidel.

The runner is deliberately sequential.  It warms each executable, alternates
the execution order, checks that every measured sample still succeeds with the
same stdout, records every raw sample, and reports medians, percentiles,
speed-up ratios and bootstrap confidence intervals.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import math
import os
import platform
import random
import shutil
import statistics
import subprocess
import sys
import time
from collections import Counter, defaultdict
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Callable


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_REFERENCE = ROOT / "reference" / "xidel-0.9.8.win32" / "xidel.exe"
DEFAULT_CANDIDATE = ROOT / "target" / "release" / "rxidel.exe"
CORPUS = ROOT / "tests" / "upstream_corpus" / "tests"
DEFAULT_OUTPUT = ROOT / "target" / "reference-benchmark"


@dataclass
class CaseSpec:
    id: str
    name: str
    category: str
    args: list[str]
    stdin_text: str | None = None
    stdin_file: str | None = None
    expected_stdout: bytes | None = None


def load_converter():
    path = ROOT / "tools" / "convert_upstream_tests.py"
    spec = importlib.util.spec_from_file_location("convert_upstream_tests", path)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


def normalize(data: bytes) -> bytes:
    out = bytearray()
    i = 0
    while i < len(data):
        if data[i] == 13 and (i + 1 == len(data) or data[i + 1] == 10):
            i += 1
            continue
        out.append(data[i])
        i += 1
    return bytes(out)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def project_relative(path: Path) -> str:
    """Render a path relative to the project root, with portable separators."""
    try:
        relative = os.path.relpath(path.resolve(), ROOT)
    except ValueError:
        # Different Windows drive: keep only the file name rather than leaking
        # a user-specific absolute path into reports.
        relative = path.name
    return Path(relative).as_posix()


def percentile(sorted_values: list[float], fraction: float) -> float:
    if not sorted_values:
        return math.nan
    if len(sorted_values) == 1:
        return sorted_values[0]
    position = (len(sorted_values) - 1) * fraction
    lower = math.floor(position)
    upper = math.ceil(position)
    if lower == upper:
        return sorted_values[lower]
    weight = position - lower
    return sorted_values[lower] * (1.0 - weight) + sorted_values[upper] * weight


def summarize(samples_ms: list[float]) -> dict:
    ordered = sorted(samples_ms)
    return {
        "n": len(ordered),
        "mean_ms": round(statistics.fmean(ordered), 4),
        "median_ms": round(statistics.median(ordered), 4),
        "stdev_ms": round(statistics.stdev(ordered), 4) if len(ordered) > 1 else 0.0,
        "min_ms": round(ordered[0], 4),
        "max_ms": round(ordered[-1], 4),
        "p10_ms": round(percentile(ordered, 0.10), 4),
        "p90_ms": round(percentile(ordered, 0.90), 4),
        "p95_ms": round(percentile(ordered, 0.95), 4),
    }


def bootstrap_speedup(
    old_ms: list[float], new_ms: list[float], rounds: int, seed: int
) -> tuple[float, float]:
    if rounds <= 0 or not old_ms or not new_ms:
        return (math.nan, math.nan)
    generator = random.Random(seed)
    ratios = []
    for _ in range(rounds):
        old_median = statistics.median(generator.choices(old_ms, k=len(old_ms)))
        new_median = statistics.median(generator.choices(new_ms, k=len(new_ms)))
        ratios.append(old_median / new_median)
    ordered = sorted(ratios)
    return (percentile(ordered, 0.025), percentile(ordered, 0.975))


def read_only_upstream_case(args: list[str]) -> bool:
    """Exclude cases with filesystem/process side effects from reuse."""
    text = "\n".join(args).lower()
    forbidden = (
        "file:write",
        "file:append",
        "file:delete",
        "file:copy",
        "file:move",
        "file:create",
        "--download",
        "--save-cookies",
        "--in-place",
        "system(",
    )
    return not any(token in text for token in forbidden)


def load_upstream_cases(selected: set[str] | None) -> tuple[list[CaseSpec], list[dict]]:
    converter = load_converter()
    parsed = converter.build_cases(
        ROOT / ".xidel-upstream" / "tests" / "tests.sh", "tests.sh", "T"
    )
    cases: list[CaseSpec] = []
    excluded: list[dict] = []
    for raw in parsed:
        if converter.case_class(raw) != "Local":
            continue
        if selected and raw["id"] not in selected and raw["name"] not in selected:
            continue
        if not read_only_upstream_case(raw["args"]):
            excluded.append(
                {
                    "id": raw["id"],
                    "name": raw["name"],
                    "category": "upstream",
                    "reason": "excluded: filesystem/process side effect",
                }
            )
            continue
        cases.append(
            CaseSpec(
                id=raw["id"],
                name=raw["name"],
                category="upstream",
                args=list(raw["args"]),
                stdin_text=raw["stdin_text"],
                stdin_file=raw["stdin_file"],
            )
        )
    return cases, excluded


def write_workload_files(work: Path) -> None:
    bench = work / "bench"
    bench.mkdir(parents=True, exist_ok=True)

    items = []
    for i in range(1, 12001):
        items.append(
            f'<item id="{i}" value="{i}"><name>Item {i}</name>'
            f"<group>{i % 17}</group></item>"
        )
    (bench / "large.xml").write_text(
        '<?xml version="1.0" encoding="UTF-8"?><items>' + "".join(items) + "</items>",
        encoding="utf-8",
    )

    rows = []
    for i in range(1, 8001):
        rows.append(f"<tr><td>Item {i}</td><td>{i}</td></tr>")
    (bench / "large.html").write_text(
        "<!DOCTYPE html><html><head><title>Large table</title></head><body>"
        "<table><tbody>" + "".join(rows) + "</tbody></table></body></html>",
        encoding="utf-8",
    )

    records = [
        {"id": i, "value": i, "name": f"Record {i}", "active": i % 2 == 0}
        for i in range(1, 10001)
    ]
    (bench / "large.json").write_text(
        json.dumps({"items": records}, separators=(",", ":")),
        encoding="utf-8",
    )

    follow = bench / "follow"
    follow.mkdir(exist_ok=True)
    links = []
    for i in range(1, 121):
        filename = f"page-{i:03}.html"
        links.append(f'<a href="{filename}">Page {i}</a>')
        (follow / filename).write_text(
            f"<html><head><title>Page {i}</title></head><body>{i}</body></html>",
            encoding="utf-8",
        )
    (follow / "index.html").write_text(
        "<html><head><title>Index</title></head><body>"
        + "".join(links)
        + "</body></html>",
        encoding="utf-8",
    )

    transform_items = []
    for i in range(1, 1201):
        transform_items.append(
            f"<item><name>Item {i}</name><value>{i}</value></item>"
        )
    (bench / "transform.xml").write_text(
        "<items>" + "".join(transform_items) + "</items>", encoding="utf-8"
    )


def workload_cases(selected: set[str] | None) -> list[CaseSpec]:
    specs = [
        CaseSpec(
            "W001",
            "startup-basic",
            "workload-startup",
            ["-e", "1 + 2"],
        ),
        CaseSpec(
            "W002",
            "xml-parse-select",
            "workload-xml-xpath",
            [
                "bench/large.xml",
                "-e",
                "string(//item[last()]/name), string(//item[1]/name)",
            ],
        ),
        CaseSpec(
            "W003",
            "xml-filter-xpath",
            "workload-xml-xpath",
            ["bench/large.xml", "-e", "count(//item[@value > 5000])"],
        ),
        CaseSpec(
            "W004",
            "html-parse-large",
            "workload-html",
            [
                "bench/large.html",
                "--input-format",
                "html",
                "-e",
                "count(//tr)",
            ],
        ),
        CaseSpec(
            "W005",
            "json-parse-large",
            "workload-json",
            [
                "bench/large.json",
                "-e",
                "count(jn:members(($json).items)), sum(jn:members(($json).items).value)",
            ],
        ),
        CaseSpec(
            "W006",
            "pattern-large-html",
            "workload-pattern",
            [
                "bench/large.html",
                "-e",
                "<table><tbody><tr><td>{name:=.}</td><td>{amount:=.}</td></tr>*</tbody></table>",
            ],
        ),
        CaseSpec(
            "W007",
            "follow-local-120",
            "workload-follow",
            [
                "bench/follow/index.html",
                "-f",
                "//a",
                "-e",
                "//title",
            ],
        ),
        CaseSpec(
            "W008",
            "transform-serialize",
            "workload-transform",
            [
                "bench/transform.xml",
                "--xquery",
                'string-length(serialize(transform(/items, function($x){ if (name($x) = "name") then <name>{upper-case(string($x))}</name> else $x })))',
            ],
        ),
        CaseSpec(
            "W009",
            "xml-serialize-large",
            "workload-serialization",
            [
                "bench/large.xml",
                "--xquery",
                "sum(for $i in //item return string-length(serialize($i)))",
            ],
        ),
        CaseSpec(
            "W010",
            "flwor-sort-6000",
            "workload-xquery",
            [
                "--xquery",
                "count(for $i in 1 to 6000 order by -$i return $i)",
            ],
        ),
        CaseSpec(
            "W011",
            "regex-loop-3000",
            "workload-xquery",
            [
                "--xquery",
                'string-length(string-join(for $i in 1 to 3000 return replace("abc123def456", "[0-9]+", "X"), ","))',
            ],
        ),
    ]
    if selected:
        specs = [s for s in specs if s.id in selected or s.name in selected]
    return specs


def run_executable(
    binary: Path, case: CaseSpec, work: Path, timeout: float
) -> dict:
    stdin = None
    if case.stdin_text is not None:
        stdin = case.stdin_text.encode("utf-8")
    elif case.stdin_file is not None:
        stdin = (work / case.stdin_file).read_bytes()
    env = os.environ.copy()
    env.pop("XIDEL_OPTIONS", None)
    env.pop("XIDEL_COLORS", None)
    if case.args and case.id.startswith("T"):
        # Upstream cases with environment assignments are supplied by the
        # converter's env field; load it again through a narrow lookup.
        env.update(case_env_overrides(case.id))
    started = time.perf_counter_ns()
    try:
        result = subprocess.run(
            [str(binary), *case.args],
            cwd=work,
            env=env,
            input=stdin,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=timeout,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
        elapsed_ms = (time.perf_counter_ns() - started) / 1_000_000.0
        return {
            "elapsed_ms": elapsed_ms,
            "exit": result.returncode,
            "stdout": result.stdout,
            "stderr": result.stderr,
            "timeout": False,
        }
    except subprocess.TimeoutExpired as exc:
        elapsed_ms = (time.perf_counter_ns() - started) / 1_000_000.0
        return {
            "elapsed_ms": elapsed_ms,
            "exit": None,
            "stdout": exc.stdout or b"",
            "stderr": exc.stderr or b"",
            "timeout": True,
        }


_CASE_ENV: dict[str, dict[str, str]] = {}


def case_env_overrides(case_id: str) -> dict[str, str]:
    return _CASE_ENV.get(case_id, {})


def prepare_workspaces(output_dir: Path) -> dict[str, Path]:
    work_root = output_dir / "work"
    if work_root.exists():
        shutil.rmtree(work_root)
    result = {}
    for name in ("reference", "candidate"):
        work = work_root / name
        shutil.copytree(CORPUS, work / "tests")
        write_workload_files(work)
        result[name] = work
    return result


def load_env_overrides() -> None:
    _CASE_ENV.clear()
    converter = load_converter()
    parsed = converter.build_cases(
        ROOT / ".xidel-upstream" / "tests" / "tests.sh", "tests.sh", "T"
    )
    for raw in parsed:
        _CASE_ENV[raw["id"]] = dict(raw["env"])


def verdict_from_ci(speedup: float, low: float, high: float) -> str:
    if not math.isfinite(low) or not math.isfinite(high):
        return "no CI"
    if low > 1.0:
        return "faster"
    if high < 1.0:
        return "slower"
    return "overlap"


def build_report(meta: dict, results: list[dict], exclusions: list[dict]) -> str:
    lines = [
        "# Reference benchmark: Xidel 0.9.8 vs rxidel",
        "",
        f"Generated: {meta['generated_at']}",
        "",
        f"- Reference: `{meta['reference']['path']}` (sha256 `{meta['reference']['sha256'][:16]}…`)",
        f"- Candidate: `{meta['candidate']['path']}` (sha256 `{meta['candidate']['sha256'][:16]}…`)",
        f"- Platform: {meta['platform']}; Python {meta['python']}",
        f"- Repeats: **{meta['repeats']}**, warmups: **{meta['warmups']}**, timeout: {meta['timeout_s']} s",
        f"- Bootstrap resamples: {meta['bootstrap_rounds']}, seed: {meta['seed']}",
        "",
        "## Method",
        "",
        "Each sample is a fresh process invocation. Execution order alternates between",
        "reference and candidate; every measured sample is checked for exit code 0 and",
        "identical normalized stdout. Timings are wall-clock durations including process",
        "startup, not CPU time. Primary metric: ratio of medians (`old / new`; >1 means",
        "new is faster). Confidence intervals are percentile bootstrap intervals for that",
        "ratio; `overlap` means the interval includes 1 and is not a clear result.",
        "",
        "## Aggregate",
        "",
    ]
    suites = meta["suites"]
    for suite in suites:
        subset = [r for r in results if r["suite"] == suite]
        if not subset:
            continue
        old_total = sum(r["reference"]["median_ms"] for r in subset)
        new_total = sum(r["candidate"]["median_ms"] for r in subset)
        geo = math.exp(
            statistics.fmean(math.log(r["speedup"]) for r in subset)
        )
        verdicts = Counter(r["verdict"] for r in subset)
        lines.extend(
            [
                f"### `{suite}` — {len(subset)} comparable cases",
                "",
                f"- Sum of per-case medians: reference **{old_total:.2f} ms**, candidate **{new_total:.2f} ms**; aggregate speed-up **{old_total / new_total:.3f}×**",
                f"- Geometric mean of per-case speed-ups: **{geo:.3f}×**",
                f"- Clear verdicts: {verdicts.get('faster', 0)} faster, {verdicts.get('slower', 0)} slower, {verdicts.get('overlap', 0)} overlapping CI",
                "",
            ]
        )
        categories = sorted({r["category"] for r in subset})
        lines.extend(
            [
                "| Category | Cases | old total median ms | new total median ms | aggregate speed-up | faster / slower / overlap |",
                "| --- | ---: | ---: | ---: | ---: | --- |",
            ]
        )
        for category in categories:
            group = [r for r in subset if r["category"] == category]
            old_sum = sum(r["reference"]["median_ms"] for r in group)
            new_sum = sum(r["candidate"]["median_ms"] for r in group)
            verdict_count = Counter(r["verdict"] for r in group)
            lines.append(
                f"| {category} | {len(group)} | {old_sum:.2f} | {new_sum:.2f} | "
                f"{old_sum / new_sum:.3f}× | {verdict_count.get('faster', 0)} / "
                f"{verdict_count.get('slower', 0)} / {verdict_count.get('overlap', 0)} |"
            )
        lines.append("")

    workloads = [r for r in results if r["suite"] == "workloads"]
    if workloads:
        lines.extend(
            [
                "## Workload cases",
                "",
                "| ID | Case | old median ms | old p10–p90 | new median ms | new p10–p90 | speed-up | 95% CI | verdict |",
                "| --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- |",
            ]
        )
        for r in workloads:
            lines.append(
                f"| {r['id']} | {r['name']} | {r['reference']['median_ms']:.2f} | "
                f"{r['reference']['p10_ms']:.2f}–{r['reference']['p90_ms']:.2f} | "
                f"{r['candidate']['median_ms']:.2f} | {r['candidate']['p10_ms']:.2f}–{r['candidate']['p90_ms']:.2f} | "
                f"{r['speedup']:.3f}× | {r['ci_low']:.3f}–{r['ci_high']:.3f} | {r['verdict']} |"
            )
        lines.append("")

    upstream = [r for r in results if r["suite"] == "upstream"]
    if upstream:
        lines.extend(
            [
                "## Upstream cases: notable results",
                "",
                "### 15 slowest reference cases",
                "",
                "| ID | Case | old median ms | new median ms | speed-up | 95% CI | verdict |",
                "| --- | --- | ---: | ---: | ---: | --- | --- |",
            ]
        )
        for r in sorted(upstream, key=lambda x: x["reference"]["median_ms"], reverse=True)[:15]:
            lines.append(
                f"| {r['id']} | {r['name']} | {r['reference']['median_ms']:.3f} | "
                f"{r['candidate']['median_ms']:.3f} | {r['speedup']:.3f}× | "
                f"{r['ci_low']:.3f}–{r['ci_high']:.3f} | {r['verdict']} |"
            )
        lines.extend(
            [
                "",
                "### Smallest candidate speed-ups (lowest median ratio)",
                "",
                "| ID | Case | old median ms | new median ms | speed-up | 95% CI | verdict |",
                "| --- | --- | ---: | ---: | ---: | --- | --- |",
            ]
        )
        for r in sorted(upstream, key=lambda x: x["speedup"])[:10]:
            lines.append(
                f"| {r['id']} | {r['name']} | {r['reference']['median_ms']:.3f} | "
                f"{r['candidate']['median_ms']:.3f} | {r['speedup']:.3f}× | "
                f"{r['ci_low']:.3f}–{r['ci_high']:.3f} | {r['verdict']} |"
            )
        lines.append("")

    if exclusions:
        lines.extend(["## Excluded from timing", ""])
        reasons = Counter(item["reason"] for item in exclusions)
        for reason, count in sorted(reasons.items()):
            lines.append(f"- {reason}: {count}")
        lines.append("")
        lines.append("Only cases where both executables exit 0 with identical normalized stdout are timed. Side-effectful cases are excluded.")
        lines.append("")

    lines.extend(
        [
            "Raw samples and complete per-case statistics are in `benchmark-results.json`;",
            "the flat table is in `benchmark-cases.csv`.",
            "",
        ]
    )
    return "\n".join(lines)


def write_outputs(
    output_dir: Path, meta: dict, results: list[dict], exclusions: list[dict]
) -> None:
    output_dir.mkdir(parents=True, exist_ok=True)
    (output_dir / "benchmark-results.json").write_text(
        json.dumps(
            {"meta": meta, "results": results, "exclusions": exclusions},
            ensure_ascii=False,
            indent=2,
        ),
        encoding="utf-8",
    )
    (output_dir / "benchmark-report.md").write_text(
        build_report(meta, results, exclusions), encoding="utf-8"
    )
    csv = [
        "suite,id,name,category,old_median_ms,new_median_ms,old_mean_ms,new_mean_ms,old_min_ms,new_min_ms,old_p10_ms,new_p10_ms,old_p90_ms,new_p90_ms,old_p95_ms,new_p95_ms,speedup,ci_low,ci_high,verdict"
    ]
    for r in results:
        csv.append(
            ",".join(
                str(v)
                for v in (
                    r["suite"],
                    r["id"],
                    r["name"],
                    r["category"],
                    r["reference"]["median_ms"],
                    r["candidate"]["median_ms"],
                    r["reference"]["mean_ms"],
                    r["candidate"]["mean_ms"],
                    r["reference"]["min_ms"],
                    r["candidate"]["min_ms"],
                    r["reference"]["p10_ms"],
                    r["candidate"]["p10_ms"],
                    r["reference"]["p90_ms"],
                    r["candidate"]["p90_ms"],
                    r["reference"]["p95_ms"],
                    r["candidate"]["p95_ms"],
                    r["speedup"],
                    r["ci_low"],
                    r["ci_high"],
                    r["verdict"],
                )
            )
        )
    (output_dir / "benchmark-cases.csv").write_text("\n".join(csv) + "\n", encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, default=DEFAULT_REFERENCE)
    parser.add_argument("--candidate", type=Path, default=DEFAULT_CANDIDATE)
    parser.add_argument(
        "--suite", choices=("upstream", "workloads", "all"), default="all"
    )
    parser.add_argument("--repeats", type=int, default=7)
    parser.add_argument("--warmups", type=int, default=1)
    parser.add_argument("--timeout", type=float, default=10.0)
    parser.add_argument("--bootstrap-rounds", type=int, default=2000)
    parser.add_argument("--seed", type=int, default=20261219)
    parser.add_argument("--output-dir", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument("--cases", help="comma-separated case IDs or names")
    parser.add_argument("--max-cases", type=int)
    args = parser.parse_args()

    reference = args.reference.resolve()
    candidate = args.candidate.resolve()
    if not reference.is_file():
        parser.error(f"reference executable not found: {reference}")
    if not candidate.is_file():
        parser.error(
            f"candidate executable not found: {candidate} (build with `cargo build --release`)"
        )
    if reference == candidate:
        parser.error("reference and candidate are the same file")
    if args.repeats < 2:
        parser.error("--repeats must be at least 2 for a variance estimate")
    if args.warmups < 0 or args.timeout <= 0 or args.bootstrap_rounds < 0:
        parser.error("warmups, timeout, or bootstrap-rounds invalid")
    selected = (
        {part.strip() for part in args.cases.split(",") if part.strip()}
        if args.cases
        else None
    )
    output_dir = args.output_dir.resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    meta = {
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "reference": {
            "path": project_relative(reference),
            "size": reference.stat().st_size,
            "sha256": sha256_file(reference),
        },
        "candidate": {
            "path": project_relative(candidate),
            "size": candidate.stat().st_size,
            "sha256": sha256_file(candidate),
        },
        "platform": platform.platform(),
        "python": platform.python_version(),
        "repeats": args.repeats,
        "warmups": args.warmups,
        "timeout_s": args.timeout,
        "bootstrap_rounds": args.bootstrap_rounds,
        "seed": args.seed,
        "suites": [],
    }
    load_env_overrides()
    workspaces = prepare_workspaces(output_dir)
    candidate_cases: list[tuple[str, CaseSpec]] = []
    if args.suite in ("upstream", "all"):
        upstream, upstream_excluded = load_upstream_cases(selected)
        candidate_cases.extend(("upstream", c) for c in upstream)
        meta["suites"].append("upstream")
    else:
        upstream_excluded = []
    if args.suite in ("workloads", "all"):
        candidate_cases.extend(("workloads", c) for c in workload_cases(selected))
        meta["suites"].append("workloads")
    if args.max_cases is not None:
        candidate_cases = candidate_cases[: args.max_cases]
    if not candidate_cases:
        parser.error("no cases selected")

    exclusions = list(upstream_excluded)
    comparable: list[tuple[str, CaseSpec, bytes]] = []
    print(
        f"preflight: {len(candidate_cases)} cases; checking identical stdout and exit 0 ...",
        flush=True,
    )
    for index, (suite, case) in enumerate(candidate_cases, 1):
        old = run_executable(reference, case, workspaces["reference"], args.timeout)
        new = run_executable(candidate, case, workspaces["candidate"], args.timeout)
        if old["timeout"] or new["timeout"]:
            reason = "excluded: timeout"
        elif old["exit"] != 0 or new["exit"] != 0:
            reason = f"excluded: exit codes {old['exit']}/{new['exit']}"
        elif normalize(old["stdout"]) != normalize(new["stdout"]):
            reason = "excluded: different stdout"
        else:
            comparable.append((suite, case, normalize(old["stdout"])))
            reason = None
        if reason:
            exclusions.append(
                {
                    "id": case.id,
                    "name": case.name,
                    "category": case.category,
                    "reason": reason,
                }
            )
        if index % 50 == 0 or index == len(candidate_cases):
            print(f"  preflight {index}/{len(candidate_cases)}", flush=True)
    if not comparable:
        print("no comparable cases", file=sys.stderr)
        write_outputs(output_dir, meta, [], exclusions)
        return 2

    results: list[dict] = []
    print(
        f"measuring: {len(comparable)} comparable cases, {args.repeats} repeats, "
        f"{args.warmups} warmups ...",
        flush=True,
    )
    for case_index, (suite, case, expected) in enumerate(comparable):
        ref_work = workspaces["reference"]
        new_work = workspaces["candidate"]
        binaries = {
            "reference": (reference, ref_work),
            "candidate": (candidate, new_work),
        }
        for warmup in range(args.warmups):
            order = (
                ("reference", "candidate")
                if (case_index + warmup + 1) % 2 == 0
                else ("candidate", "reference")
            )
            for label in order:
                binary, work = binaries[label]
                run_executable(binary, case, work, args.timeout)
        samples: dict[str, list[float]] = {"reference": [], "candidate": []}
        for repeat in range(args.repeats):
            order = (
                ("reference", "candidate")
                if (case_index + repeat) % 2 == 0
                else ("candidate", "reference")
            )
            for label in order:
                binary, work = binaries[label]
                sample = run_executable(binary, case, work, args.timeout)
                if (
                    sample["timeout"]
                    or sample["exit"] != 0
                    or normalize(sample["stdout"]) != expected
                ):
                    raise RuntimeError(
                        f"measured sample changed behaviour for {case.id} {case.name} ({label}): "
                        f"exit={sample['exit']} timeout={sample['timeout']}"
                    )
                samples[label].append(round(sample["elapsed_ms"], 4))
        old_stats = summarize(samples["reference"])
        new_stats = summarize(samples["candidate"])
        speedup = old_stats["median_ms"] / new_stats["median_ms"]
        seed = int(
            hashlib.sha256(f"{args.seed}:{case.id}:{case.name}".encode()).hexdigest()[:16],
            16,
        )
        ci_low, ci_high = bootstrap_speedup(
            samples["reference"], samples["candidate"], args.bootstrap_rounds, seed
        )
        results.append(
            {
                "suite": suite,
                "id": case.id,
                "name": case.name,
                "category": case.category,
                "args": case.args,
                "reference": {**old_stats, "samples_ms": samples["reference"]},
                "candidate": {**new_stats, "samples_ms": samples["candidate"]},
                "speedup": round(speedup, 4),
                "ci_low": round(ci_low, 4),
                "ci_high": round(ci_high, 4),
                "verdict": verdict_from_ci(speedup, ci_low, ci_high),
            }
        )
        if (case_index + 1) % 25 == 0 or case_index + 1 == len(comparable):
            print(f"  measured {case_index + 1}/{len(comparable)}", flush=True)

    write_outputs(output_dir, meta, results, exclusions)
    print(f"report: {project_relative(output_dir / 'benchmark-report.md')}")
    for suite in meta["suites"]:
        subset = [r for r in results if r["suite"] == suite]
        if not subset:
            continue
        old_total = sum(r["reference"]["median_ms"] for r in subset)
        new_total = sum(r["candidate"]["median_ms"] for r in subset)
        geo = math.exp(statistics.fmean(math.log(r["speedup"]) for r in subset))
        verdicts = Counter(r["verdict"] for r in subset)
        print(
            f"{suite}: {len(subset)} cases; medians sum {old_total:.1f} / {new_total:.1f} ms; "
            f"aggregate {old_total / new_total:.3f}x; geomean {geo:.3f}x; "
            f"{verdicts.get('faster', 0)} faster, {verdicts.get('slower', 0)} slower, "
            f"{verdicts.get('overlap', 0)} overlap"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
