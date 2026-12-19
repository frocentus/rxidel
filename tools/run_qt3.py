#!/usr/bin/env python3
"""Run a self-contained, dependency-aware subset of the W3C QT3 test suite.

This is an initial XQuery/XPath conformance harness, not a claim that all QT3
features are covered. Tests that need schemas, loaded documents, external
variables or assertion kinds not implemented here are reported as skipped with
an explicit reason. No network access is needed when --suite points at a
checkout of https://github.com/w3c/qt3tests.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import urllib.request
import xml.etree.ElementTree as ET
from collections import Counter
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent
NS = {"q": "http://www.w3.org/2010/09/qt-fots-catalog"}
RAW_ROOT = "https://raw.githubusercontent.com/w3c/qt3tests/master/"
ALLOWED_SPECS = {
    "XP20", "XP20+", "XP30", "XP30+", "XP31", "XP31+",
    "XQ10", "XQ10+", "XQ11", "XQ11+", "XQ30", "XQ30+", "XQ31", "XQ31+",
}
SUPPORTED_FEATURES = {
    "higherOrderFunctions", "advanced-uca-fallback", "schemaValidation",
}


def local_name(element: ET.Element) -> str:
    return element.tag.rsplit("}", 1)[-1]


def project_relative(path: Path) -> str:
    try:
        return Path(os.path.relpath(path.resolve(), ROOT)).as_posix()
    except ValueError:
        return path.name


def read_xml(path: Path) -> ET.Element:
    return ET.parse(path).getroot()


def download_suite(destination: Path, selected: set[str] | None) -> None:
    destination.mkdir(parents=True, exist_ok=True)
    catalog_path = destination / "catalog.xml"

    def fetch(relative: str, target: Path) -> None:
        target.parent.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen(RAW_ROOT + relative, timeout=30) as response:
            target.write_bytes(response.read())

    fetch("catalog.xml", catalog_path)
    catalog = read_xml(catalog_path)
    entries = catalog.findall("q:test-set", NS)
    wanted = [
        entry for entry in entries
        if selected is None or entry.get("name") in selected
    ]
    auxiliary_files: set[str] = set()

    def remember_auxiliary(root: ET.Element, base: str) -> None:
        for element in root.iter():
            if local_name(element) in {"source", "schema", "collection"}:
                filename = element.get("file")
                if filename and "://" not in filename:
                    auxiliary_files.add((Path(base) / filename).as_posix())

    remember_auxiliary(catalog, "")
    for entry in wanted:
        relative = entry.get("file")
        if not relative:
            continue
        target = (destination / relative).resolve()
        if destination.resolve() not in target.parents:
            raise ValueError(f"unsafe test-set path: {relative}")
        fetch(relative, target)
        remember_auxiliary(read_xml(target), str(Path(relative).parent))
    for relative in sorted(auxiliary_files):
        target = (destination / relative).resolve()
        if destination.resolve() not in target.parents:
            raise ValueError(f"unsafe auxiliary path: {relative}")
        fetch(relative, target)
    print(
        f"downloaded {len(wanted)} test-set files and {len(auxiliary_files)} "
        f"source/schema files to {project_relative(destination)}"
    )


def environment_definitions(catalog: ET.Element, test_set: ET.Element) -> dict[str, ET.Element]:
    definitions: dict[str, ET.Element] = {}
    for scope in (catalog, test_set):
        for env in scope.findall("q:environment", NS):
            name = env.get("name")
            if name:
                definitions[name] = env
    return definitions


def environment_is_supported(
    env: ET.Element | None,
    definitions: dict[str, ET.Element],
    seen: set[str] | None = None,
) -> tuple[bool, dict[str, object], str]:
    """Return (supported, environment description, reason)."""
    empty: dict[str, object] = {"namespaces": [], "params": [], "sources": [], "schemas": []}
    if env is None:
        return True, empty, ""
    seen = set() if seen is None else seen
    if env.get("ref"):
        name = env.get("ref")
        if name in seen or name not in definitions:
            return False, empty, f"missing/cyclic environment {name!r}"
        return environment_is_supported(definitions[name], definitions, seen | {name})
    namespaces: list[tuple[str, str]] = []
    params: list[tuple[str, str]] = []
    sources: list[str] = []
    schemas: list[str] = []
    for child in env:
        kind = local_name(child)
        if kind in {"description", "created"}:
            continue
        if kind == "namespace":
            prefix = child.get("prefix", "")
            uri = child.get("uri", "")
            namespaces.append((prefix, uri))
            continue
        if kind == "param":
            name = child.get("name")
            select = child.get("select")
            if not name or select is None or child.get("as"):
                return False, empty, "unsupported parameter declaration"
            params.append((name, select))
            continue
        if kind == "source":
            allowed_attributes = {"file", "role", "validation", "uri"}
            if not set(child.attrib).issubset(allowed_attributes) or child.get("role") != ".":
                return False, empty, "source feature beyond a single context document"
            filename = child.get("file")
            if not filename:
                return False, empty, "source without file"
            sources.append(filename)
            continue
        if kind == "schema":
            filename = child.get("file")
            if not filename:
                return False, empty, "schema without file"
            schemas.append(filename)
            continue
        return False, empty, f"environment feature {kind}"
    return True, {
        "namespaces": namespaces, "params": params, "sources": sources,
        "schemas": schemas,
    }, ""


def dependency_supported(test_case: ET.Element, set_root: ET.Element) -> tuple[bool, str]:
    dependencies = list(set_root.findall("q:dependency", NS))
    dependencies += list(test_case.findall("q:dependency", NS))
    for dependency in dependencies:
        kind = dependency.get("type", "")
        values = (dependency.get("value") or "").split()
        if kind == "feature" and values and all(
            value in SUPPORTED_FEATURES for value in values
        ):
            continue
        if kind == "unicode-version" and values == ["7.0"]:
            continue
        if kind != "spec":
            return False, f"dependency {kind}:{' '.join(values)}"
        unsupported = [value for value in values if value not in ALLOWED_SPECS]
        if unsupported:
            return False, "spec dependency " + " ".join(unsupported)
    return True, ""


def legacy_version(test_case: ET.Element, set_root: ET.Element) -> str | None:
    dependencies = list(set_root.findall("q:dependency", NS))
    dependencies += list(test_case.findall("q:dependency", NS))
    for dependency in dependencies:
        if dependency.get("type") != "spec":
            continue
        values = (dependency.get("value") or "").split()
        if values and all(
            value in {"XP20", "XQ10", "XQ11", "XP10"} for value in values
        ) and not any(value.endswith("+") for value in values):
            return "1.0"
    return None


class UnsupportedAssertion(Exception):
    pass


def normalize_result(text: str, collapse: bool = False) -> str:
    text = text.replace("\r\n", "\n").strip()
    return " ".join(text.split()) if collapse else text


def evaluate_assertion(assertion: ET.Element, result: subprocess.CompletedProcess[bytes]) -> bool:
    kind = local_name(assertion)
    stdout = result.stdout.decode("utf-8", "replace")
    stderr = result.stderr.decode("utf-8", "replace")
    if kind == "result":
        children = list(assertion)
        if not children:
            return normalize_result(stdout) == normalize_result(assertion.text or "")
        return all(evaluate_assertion(child, result) for child in children)
    if kind == "all-of":
        return all(evaluate_assertion(child, result) for child in assertion)
    if kind == "any-of":
        return any(evaluate_assertion(child, result) for child in assertion)
    if kind == "not":
        return not all(evaluate_assertion(child, result) for child in assertion)
    if kind in {"error", "assert-error"}:
        if result.returncode == 0:
            return False
        expected = assertion.get("code")
        return not expected or expected.lower() in (stdout + stderr).lower()
    if result.returncode != 0:
        return False
    if kind in {"assert-true", "assert-false"}:
        expected = "true" if kind == "assert-true" else "false"
        return normalize_result(stdout) == expected
    if kind == "assert-empty":
        return normalize_result(stdout) in {"", "()"}
    if kind in {"assert-eq", "assert-equal", "assert-string-value"}:
        collapse = assertion.get("normalize-space", "true") != "false"
        return normalize_result(stdout, collapse) == normalize_result(
            assertion.text or "", collapse
        )
    raise UnsupportedAssertion(kind)


def equality_assertion(assertion: ET.Element) -> ET.Element | None:
    """Return an assert-eq element if the result can be checked by deep-equal."""
    kind = local_name(assertion)
    if kind == "result":
        children = list(assertion)
        return equality_assertion(children[0]) if len(children) == 1 else None
    if kind in {"assert-eq", "assert-equal"}:
        return assertion
    return None


SUPPORTED_ASSERTIONS = {
    "result", "all-of", "any-of", "not", "error", "assert-error",
    "assert-true", "assert-false", "assert-empty", "assert-eq",
    "assert-equal", "assert-deep-eq", "assert-string-value", "assert-type",
    "assert",
}


def find_unsupported_assertion(assertion: ET.Element) -> str | None:
    kind = local_name(assertion)
    if kind not in SUPPORTED_ASSERTIONS:
        return kind
    for child in assertion:
        unsupported = find_unsupported_assertion(child)
        if unsupported:
            return unsupported
    return None


def equality_query(query: str, expected: str) -> str:
    # assert-eq stores the expected XDM value as an XPath expression. Comparing
    # inside the engine avoids raw-output quoting/formatting differences.
    return f"deep-equal(({query}), ({expected}))"


def apply_parameters(query: str, params: list[tuple[str, str]]) -> tuple[str, str]:
    declarations: list[str] = []
    for name, select in params:
        pattern = re.compile(
            r"declare\s+variable\s+\$" + re.escape(name) + r"\s+external\s*;",
            re.IGNORECASE,
        )
        replacement = f"declare variable ${name} := ({select});"
        query, _ = pattern.subn("", query, count=1)
        declarations.append(replacement + "\n")
    return "".join(declarations), query


def evaluate_assertion_candidate(
    assertion: ET.Element,
    candidate: Path,
    query: str,
    prolog: str,
    timeout: float,
    inputs: tuple[str, ...] = (),
) -> tuple[bool, subprocess.CompletedProcess[bytes] | None]:
    """Evaluate one QT3 assertion independently against the candidate."""
    kind = local_name(assertion)
    if kind == "result":
        children = list(assertion)
        if not children:
            procedure = run_checked(candidate, prolog + query, timeout, inputs)
            if procedure is None:
                return False, None
            return normalize_result(procedure.stdout.decode("utf-8", "replace")) == normalize_result(assertion.text or ""), procedure
        for child in children:
            passed, procedure = evaluate_assertion_candidate(child, candidate, query, prolog, timeout, inputs)
            if not passed:
                return False, procedure
        return True, procedure
    if kind == "all-of":
        procedure = None
        for child in assertion:
            passed, procedure = evaluate_assertion_candidate(child, candidate, query, prolog, timeout, inputs)
            if not passed:
                return False, procedure
        return True, procedure
    if kind == "any-of":
        procedure = None
        for child in assertion:
            passed, procedure = evaluate_assertion_candidate(child, candidate, query, prolog, timeout, inputs)
            if passed:
                return True, procedure
        return False, procedure
    if kind == "not":
        passed, procedure = evaluate_assertion_candidate(assertion[0], candidate, query, prolog, timeout, inputs)
        return not passed, procedure
    if kind in {"assert-eq", "assert-equal", "assert-deep-eq"}:
        procedure = run_checked(
            candidate, prolog + equality_query(query, assertion.text or ""), timeout, inputs
        )
        return (
            procedure is not None
            and procedure.returncode == 0
            and normalize_result(procedure.stdout.decode("utf-8", "replace")) == "true",
            procedure,
        )
    if kind == "assert-type":
        procedure = run_checked(
            candidate, prolog + f"(({query}) instance of {assertion.text.strip()})", timeout, inputs
        )
        return (
            procedure is not None
            and procedure.returncode == 0
            and normalize_result(procedure.stdout.decode("utf-8", "replace")) == "true",
            procedure,
        )
    if kind == "assert":
        procedure = run_checked(
            candidate,
            prolog + f"let $result := ({query}) return ({assertion.text or ''})",
            timeout,
            inputs,
        )
        return (
            procedure is not None
            and procedure.returncode == 0
            and normalize_result(procedure.stdout.decode("utf-8", "replace")) == "true",
            procedure,
        )
    procedure = run_checked(candidate, prolog + query, timeout, inputs)
    if procedure is None:
        return False, None
    return evaluate_assertion(assertion, procedure), procedure


def run_checked(
    candidate: Path,
    query: str,
    timeout: float,
    inputs: tuple[str, ...] = (),
) -> subprocess.CompletedProcess[bytes] | None:
    try:
        return run_case(candidate, query, timeout, inputs)
    except subprocess.TimeoutExpired:
        return None


def run_case(
    candidate: Path,
    query: str,
    timeout: float,
    inputs: tuple[str, ...] = (),
) -> subprocess.CompletedProcess[bytes]:
    env = os.environ.copy()
    env.pop("XIDEL_OPTIONS", None)
    env.pop("XIDEL_COLORS", None)
    return subprocess.run(
        [
            str(candidate), "--output-encoding", "utf-8",
            "--xquery", query,
            *inputs,
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
        env=env,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", type=Path, help="QT3 checkout or catalog.xml")
    parser.add_argument("--download", type=Path, metavar="DIR",
                        help="download the catalog and selected XML test sets first")
    parser.add_argument("--test-set", action="append", default=[],
                        help="test-set name (repeatable; default: all downloaded)")
    parser.add_argument("--candidate", type=Path,
                        default=ROOT / "target/release/rxidel.exe")
    parser.add_argument("--output-dir", type=Path,
                        default=ROOT / "target/qt3-conformance")
    parser.add_argument("--timeout", type=float, default=10.0)
    parser.add_argument("--limit", type=int, default=0)
    parser.add_argument("--fail-on-failure", action="store_true")
    args = parser.parse_args()

    selected = set(args.test_set) or None
    if args.download:
        download_suite(args.download, selected)
        args.suite = args.download / "catalog.xml"
    if not args.suite:
        parser.error("provide --suite CATALOG or --download DIR")
    catalog_path = args.suite / "catalog.xml" if args.suite.is_dir() else args.suite
    suite_dir = catalog_path.parent
    candidate = args.candidate.resolve()
    if not candidate.is_file():
        parser.error(f"candidate executable not found: {candidate}")
    catalog = read_xml(catalog_path)
    report: dict[str, object] = {
        "suite": project_relative(suite_dir),
        "candidate": project_relative(candidate),
        "summary": {"passed": 0, "failed": 0, "skipped": 0, "total": 0},
        "sets": {},
        "failures": [],
        "skipped": [],
    }
    counts: Counter[str] = Counter()
    executed = 0
    for entry in catalog.findall("q:test-set", NS):
        set_name = entry.get("name", "")
        relative = entry.get("file")
        if selected is not None and set_name not in selected:
            continue
        if not relative:
            continue
        path = suite_dir / relative
        if not path.exists():
            continue
        test_set = read_xml(path)
        definitions = environment_definitions(catalog, test_set)
        set_counts: Counter[str] = Counter()
        for test_case in test_set.findall("q:test-case", NS):
            label = f"{set_name}:{test_case.get('name', '?')}"
            supported, dependency_reason = dependency_supported(test_case, test_set)
            if not supported:
                counts["skipped"] += 1
                counts[dependency_reason] += 1
                report["skipped"].append({"case": label, "reason": dependency_reason})
                continue
            env = test_case.find("q:environment", NS)
            if env is None:
                env = next(
                    (
                        candidate_env
                        for candidate_env in test_set.findall("q:environment", NS)
                        if not candidate_env.get("name")
                    ),
                    None,
                )
            env_ok, env_info, env_reason = environment_is_supported(env, definitions)
            if not env_ok:
                counts["skipped"] += 1
                report["skipped"].append({"case": label, "reason": env_reason})
                continue
            namespaces = env_info["namespaces"]
            params = env_info["params"]
            source_files = env_info["sources"]
            schema_files = env_info["schemas"]
            query = test_case.findtext("q:test", default="", namespaces=NS)
            result_spec = test_case.find("q:result", NS)
            if not query.strip() or result_spec is None:
                counts["skipped"] += 1
                report["skipped"].append({"case": label, "reason": "missing test/result"})
                continue
            unsupported_assertion = find_unsupported_assertion(result_spec)
            if unsupported_assertion:
                counts["skipped"] += 1
                report["skipped"].append({
                    "case": label, "reason": f"assertion {unsupported_assertion}"
                })
                continue
            inputs: list[str] = []
            missing_source = None
            for source_file in source_files:
                source_path = next(
                    (
                        candidate_path
                        for candidate_path in (
                            (path.parent / source_file).resolve(),
                            (suite_dir / source_file).resolve(),
                        )
                        if candidate_path.is_file()
                    ),
                    None,
                )
                if source_path is None:
                    missing_source = f"missing environment source {source_file!r}"
                    break
                if suite_dir.resolve() not in source_path.parents:
                    missing_source = f"unsafe environment source {source_file!r}"
                    break
                inputs.append(str(source_path))
            if missing_source:
                counts["skipped"] += 1
                report["skipped"].append({"case": label, "reason": missing_source})
                continue
            schema_text = None
            for schema_file in schema_files:
                schema_path = next(
                    (
                        candidate_path
                        for candidate_path in (
                            (path.parent / schema_file).resolve(),
                            (suite_dir / schema_file).resolve(),
                        )
                        if candidate_path.is_file()
                    ),
                    None,
                )
                if schema_path is None or suite_dir.resolve() not in schema_path.parents:
                    missing_source = f"missing/unsafe schema {schema_file!r}"
                    break
                schema_text = schema_path.read_text(encoding="utf-8")
                break
            if missing_source:
                counts["skipped"] += 1
                report["skipped"].append({"case": label, "reason": missing_source})
                continue
            parameter_prolog, query = apply_parameters(query, params)
            if schema_text is not None:
                escaped_schema = schema_text.replace('"', '""')
                query = (
                    'if (x:validate-xsd((.), "' + escaped_schema + '")) '
                    'then (' + query + ') '
                    'else error(QName("http://www.w3.org/2005/xqt-errors","FODC0002"), '
                    '"source document failed XSD validation")'
                )
            version = legacy_version(test_case, test_set)
            version_prolog = f'xquery version "{version}";\n' if version else ""
            namespace_prolog = "".join(
                (
                    f'declare namespace {prefix} = "{uri}";\n'
                    if prefix
                    else f'declare default element namespace "{uri}";\n'
                )
                for prefix, uri in namespaces
            )
            prolog = version_prolog + parameter_prolog + namespace_prolog
            try:
                passed, procedure = evaluate_assertion_candidate(
                    result_spec,
                    candidate,
                    query,
                    prolog,
                    args.timeout,
                    tuple(inputs),
                )
            except UnsupportedAssertion as error:
                counts["skipped"] += 1
                report["skipped"].append({
                    "case": label, "reason": f"assertion {error}"
                })
                continue
            executed += 1
            if passed:
                counts["passed"] += 1
                set_counts["passed"] += 1
            else:
                counts["failed"] += 1
                set_counts["failed"] += 1
                report["failures"].append({
                    "case": label,
                    "query": query,
                    "stdout": "" if procedure is None else procedure.stdout.decode("utf-8", "replace")[:1000],
                    "stderr": "" if procedure is None else procedure.stderr.decode("utf-8", "replace")[:1000],
                    "timeout": procedure is None,
                })
            if args.limit and executed >= args.limit:
                break
        report["sets"][set_name] = dict(set_counts)
        if args.limit and executed >= args.limit:
            break
    counts["total"] = counts["passed"] + counts["failed"] + counts["skipped"]
    report["summary"] = {key: counts[key] for key in ("passed", "failed", "skipped", "total")}
    report["skip_reasons"] = dict(
        sorted(Counter(item["reason"] for item in report["skipped"]).items())
    )
    args.output_dir.mkdir(parents=True, exist_ok=True)
    (args.output_dir / "qt3-results.json").write_text(
        json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    lines = [
        "# QT3 conformance baseline",
        "",
        f"- Candidate: `{report['candidate']}`",
        f"- Suite: `{report['suite']}`",
        f"- Executed: **{counts['passed'] + counts['failed']}**",
        f"- Passed: **{counts['passed']}**, failed: **{counts['failed']}**, skipped: **{counts['skipped']}**",
        "",
        "This is a self-contained subset result. Source documents, external "
        "parameters, assertion types, higher-order functions, legacy modes, UCA "
        "fallback, schema environments and Unicode-version cases are executed. "
        "Schema environments validate their source documents and attach basic "
        "schema-aware string typing. Any remaining skipped case is unmeasured, "
        "neither passed nor failed. This is not a full QT3 conformance score.",
        "",
        "## Test sets",
        "",
        "| Test set | Passed | Failed |",
        "| --- | ---: | ---: |",
    ]
    for name, values in report["sets"].items():
        lines.append(f"| {name} | {values.get('passed', 0)} | {values.get('failed', 0)} |")
    if report["skip_reasons"]:
        lines += [
            "",
            "## Skipped cases by reason",
            "",
            "| Skip reason | Cases |",
            "| --- | ---: |",
        ]
        for reason, count in sorted(
            report["skip_reasons"].items(), key=lambda item: (-item[1], item[0])
        ):
            lines.append(f"| {reason} | {count} |")
    if report["failures"]:
        lines += ["", "## First failures", ""]
        for failure in report["failures"][:30]:
            lines += [
                f"### {failure['case']}",
                "",
                "```xquery",
                failure["query"],
                "```",
                "",
                "stdout: `" + failure["stdout"].replace("`", "'") + "`",
                "",
                "stderr: `" + failure["stderr"].replace("`", "'") + "`",
                "",
            ]
    (args.output_dir / "qt3-report.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(
        f"QT3 subset: {counts['passed']} passed, {counts['failed']} failed, "
        f"{counts['skipped']} skipped; report: "
        f"{project_relative(args.output_dir / 'qt3-report.md')}"
    )
    return 1 if args.fail_on_failure and counts["failed"] else 0


if __name__ == "__main__":
    sys.exit(main())
