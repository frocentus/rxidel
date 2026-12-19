#!/usr/bin/env python3
"""Convert the upstream Xidel shell test suite into Rust test-case data.

The upstream suite defines test cases as invocations of ``tests/test.sh`` in
``tests/tests.sh`` and ``tests/tests-file-module.sh``.  Each invocation names a
fixture in ``tests/output/<name>``.  This script parses those two shell files
(stripping comments, grouping multi-line quoted arguments, splitting echo pipes
and stdin redirections, and expanding the file-module suite's shell variables)
and writes ``tests/support/upstream_cases.rs``.

Run from the repository root:

    python tools/convert_upstream_tests.py --upstream .xidel-upstream

Network-dependent cases and the file-module suite are retained in the generated
inventory but marked with their class.  Known local incompatibilities live in
``tools/known_gaps.json``, known network gaps in
``tools/known_gaps_network.json`` and known file-module gaps in
``tools/known_gaps_file_module.json``.  Entries are matched by generated case
id; the name and case class are checked as guards against accidental drift.
"""

from __future__ import annotations

import argparse
import json
import re
import shlex
import subprocess
from pathlib import Path


def strip_comment(line: str, start_state: int) -> tuple[str, int]:
    """Strip a shell comment while preserving quoted '#' characters.

    ``state`` is 0 outside quotes, 1 inside single quotes and 2 inside double
    quotes.  The script keeps this state across physical lines, because test
    arguments may span lines.
    """
    state = start_state
    out: list[str] = []
    i = 0
    while i < len(line):
        c = line[i]
        if state == 0:
            if c == "'":
                state = 1
                out.append(c)
            elif c == '"':
                state = 2
                out.append(c)
            elif c == "\\":
                out.append(c)
                i += 1
                if i < len(line):
                    out.append(line[i])
            elif c == "#" and (i == 0 or line[i - 1].isspace()):
                break
            else:
                out.append(c)
        elif state == 1:
            out.append(c)
            if c == "'":
                state = 0
        else:
            out.append(c)
            if c == "\\":
                i += 1
                if i < len(line):
                    out.append(line[i])
            elif c == '"':
                state = 0
        i += 1
    return "".join(out), state


def parse_commands(path: Path) -> list[tuple[str, dict[str, str], dict[str, str]]]:
    """Return logical test commands with their shell export/variable state."""
    lines = path.read_text(encoding="utf-8").splitlines()
    commands: list[tuple[str, dict[str, str], dict[str, str]]] = []
    current: list[str] = []
    state = 0
    exports: dict[str, str] = {}
    shellvars: dict[str, str] = {}

    for raw in lines:
        code, state = strip_comment(raw, state)
        stripped = code.strip()

        if not current:
            if not stripped:
                continue
            if stripped.startswith("export "):
                m = re.match(r"export\s+([A-Za-z_][A-Za-z0-9_]*)=(.*)", stripped)
                if m:
                    try:
                        toks = shlex.split(m.group(2).strip())
                    except ValueError:
                        toks = [m.group(2).strip()]
                    exports[m.group(1)] = toks[0] if toks else ""
                continue

            is_command = "tests/test.sh" in stripped or stripped.startswith("echo")
            if not is_command:
                m = re.match(r"([A-Za-z_][A-Za-z0-9_]*)=(.*)", stripped)
                if m:
                    try:
                        toks = shlex.split(m.group(2).strip())
                    except ValueError:
                        toks = [m.group(2).strip()]
                    shellvars[m.group(1)] = toks[0] if toks else ""
                continue

        current.append(code)
        if state == 0 and not stripped.endswith("\\"):
            command = "\n".join(current).strip()
            if command.endswith("\\"):
                command = command[:-1].strip()
            current = []
            if "tests/test.sh" in command:
                commands.append((command, dict(exports), dict(shellvars)))

    if current:
        command = "\n".join(current).strip()
        if "tests/test.sh" in command:
            commands.append((command, dict(exports), dict(shellvars)))
    return commands


def unescape_shell_dollars(command: str) -> str:
    """Remove shell escaping before ``$`` outside single-quoted text.

    Python's ``shlex`` keeps ``\\$`` inside double quotes, while POSIX shells
    pass a literal ``$``.  The file-module test script relies on that shell
    behavior for XQuery variables such as ``\\$temp``.
    """
    out: list[str] = []
    state = 0  # 0 outside quotes, 1 single-quoted, 2 double-quoted
    i = 0
    while i < len(command):
        c = command[i]
        if state == 0 and c == "'":
            state = 1
            out.append(c)
            i += 1
        elif state == 1 and c == "'":
            state = 0
            out.append(c)
            i += 1
        elif state == 0 and c == '"':
            state = 2
            out.append(c)
            i += 1
        elif state == 2 and c == '"':
            state = 0
            out.append(c)
            i += 1
        elif c == "\\" and state != 1 and i + 1 < len(command):
            if command[i + 1] == "$":
                out.append("$")
                i += 2
            else:
                out.append(c)
                out.append(command[i + 1])
                i += 2
        else:
            out.append(c)
            i += 1
    return "".join(out)


def split_case(
    command: str,
    exports: dict[str, str],
    shellvars: dict[str, str],
) -> dict:
    tokens = shlex.split(unescape_shell_dollars(command), posix=True)
    env = dict(exports)

    i = 0
    while i < len(tokens) and re.match(r"^[A-Za-z_][A-Za-z0-9_]*=", tokens[i]):
        key, value = tokens[i].split("=", 1)
        env[key] = value
        i += 1

    stdin_text: str | None = None
    stdin_file: str | None = None

    if i < len(tokens) and tokens[i] == "echo":
        pipe = tokens.index("|", i)
        stdin_text = " ".join(tokens[i + 1 : pipe]) + "\n"
        i = pipe + 1

    if i >= len(tokens) or tokens[i] != "tests/test.sh":
        raise ValueError(f"unsupported command: {command[:120]}")

    raw_args = tokens[i + 1 :]
    args: list[str] = []
    j = 0
    while j < len(raw_args):
        if raw_args[j] == "<":
            if j + 1 >= len(raw_args):
                raise ValueError(f"redirection without target: {command[:120]}")
            stdin_file = raw_args[j + 1]
            j += 2
            continue
        if raw_args[j] in (">", ">/dev/null"):
            if raw_args[j] == ">":
                j += 2
            else:
                j += 1
            continue

        token = raw_args[j]
        for key, value in shellvars.items():
            token = token.replace("${" + key + "}", value).replace("$" + key, value)
        if token == "$ARGS" and "ARGS" in shellvars:
            token = shellvars["ARGS"]
        args.append(token)
        j += 1

    if not args:
        raise ValueError(f"command has no test name: {command[:120]}")

    return {
        "name": args[0],
        "args": args[1:],
        "env": env,
        "stdin_text": stdin_text,
        "stdin_file": stdin_file,
    }


def is_network_case(case: dict) -> bool:
    """True when the command actually fetches an HTTP(S) resource.

    A bare ``http://`` in an XPath error-namespace URI (``Q{http://...}``) must
    not classify a local test as network-dependent.
    """
    for value in [case["name"], *case["args"]]:
        if re.match(r"^https?://", value):
            return True
        if re.search(r'url["\']?\s*[:=]\s*["\']https?://', value):
            return True
        if re.search(r'doc\(\s*["\']https?://', value):
            return True
    return False


def case_class(case: dict) -> str:
    if case["suite"] == "tests-file-module.sh":
        return "FileModule"
    if is_network_case(case):
        return "Network"
    return "Local"


def rust_string(value: str) -> str:
    out = ['"']
    for ch in value:
        if ch == "\\":
            out.append("\\\\")
        elif ch == '"':
            out.append('\\"')
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif ch == "\t":
            out.append("\\t")
        elif ord(ch) < 0x20:
            out.append(f"\\u{{{ord(ch):x}}}")
        else:
            out.append(ch)
    out.append('"')
    return "".join(out)


def load_known_gaps(path: Path) -> dict[str, tuple[str, str]]:
    data = json.loads(path.read_text(encoding="utf-8"))
    gaps: dict[str, tuple[str, str]] = {}
    for entry in data:
        cid = entry["id"]
        if cid in gaps:
            raise ValueError(f"duplicate known-gap id {cid}")
        gaps[cid] = (entry["name"], entry["reason"])
    return gaps


def build_cases(
    test_script: Path,
    suite: str,
    prefix: str,
) -> list[dict]:
    result = []
    for idx, (command, exports, shellvars) in enumerate(parse_commands(test_script)):
        case = split_case(command, exports, shellvars)
        case["id"] = f"{prefix}{idx + 1:04d}" if prefix.startswith("T") else f"{prefix}{idx + 1:03d}"
        case["suite"] = suite
        case["raw"] = command
        result.append(case)
    return result


def render_cases(
    cases: list[dict],
    known_gaps_by_class: dict[str, dict[str, tuple[str, str]]],
    commit: str,
) -> str:
    lines: list[str] = []
    lines.append("// @generated by tools/convert_upstream_tests.py")
    lines.append(f"// Source: deep-soft/xidel tests/ at commit {commit}")
    lines.append("// Do not edit this file by hand; regenerate it instead.")
    lines.append("")
    lines.append("#[derive(Clone, Copy, Debug, PartialEq, Eq)]")
    lines.append("pub enum CaseClass {")
    lines.append("    Local,")
    lines.append("    Network,")
    lines.append("    FileModule,")
    lines.append("}")
    lines.append("")
    lines.append("#[derive(Clone, Copy, Debug)]")
    lines.append("pub enum StdinSpec {")
    lines.append("    None,")
    lines.append("    Text(&'static str),")
    lines.append("    File(&'static str),")
    lines.append("}")
    lines.append("")
    lines.append("#[derive(Clone, Copy, Debug)]")
    lines.append("pub struct Case {")
    lines.append("    pub id: &'static str,")
    lines.append("    pub name: &'static str,")
    lines.append("    pub suite: &'static str,")
    lines.append("    pub class: CaseClass,")
    lines.append("    pub args: &'static [&'static str],")
    lines.append("    pub env: &'static [(&'static str, &'static str)],")
    lines.append("    pub stdin: StdinSpec,")
    lines.append("    pub known_gap: Option<&'static str>,")
    lines.append("}")
    lines.append("")
    lines.append(f"pub const UPSTREAM_COMMIT: &str = {rust_string(commit)};")
    lines.append("")
    lines.append("pub const CASES: &[Case] = &[")
    for case in cases:
        class_key = case_class(case)
        class_name = f"CaseClass::{class_key}"

        known_gap = None
        gap = known_gaps_by_class[class_key].get(case["id"])
        if gap is not None:
            if gap[0] != case["name"]:
                raise ValueError(
                    f"known-gap id drift for {case['id']}: {gap[0]} != {case['name']}"
                )
            known_gap = gap[1]

        if case["stdin_text"] is not None:
            stdin = f"StdinSpec::Text({rust_string(case['stdin_text'])})"
        elif case["stdin_file"] is not None:
            stdin = f"StdinSpec::File({rust_string(case['stdin_file'])})"
        else:
            stdin = "StdinSpec::None"

        lines.append("    Case {")
        lines.append(f"        id: {rust_string(case['id'])},")
        lines.append(f"        name: {rust_string(case['name'])},")
        lines.append(f"        suite: {rust_string(case['suite'])},")
        lines.append(f"        class: {class_name},")
        args = ", ".join(rust_string(a) for a in case["args"])
        if len(args) > 100:
            lines.append("        args: &[")
            for arg in case["args"]:
                lines.append(f"            {rust_string(arg)},")
            lines.append("        ],")
        else:
            lines.append(f"        args: &[{args}],")
        if case["env"]:
            env = ", ".join(
                f"({rust_string(k)}, {rust_string(v)})"
                for k, v in sorted(case["env"].items())
            )
            lines.append(f"        env: &[{env}],")
        else:
            lines.append("        env: &[],")
        lines.append(f"        stdin: {stdin},")
        lines.append(
            "        known_gap: "
            + (f"Some({rust_string(known_gap)})" if known_gap is not None else "None")
            + ","
        )
        lines.append("    },")
    lines.append("];")
    lines.append("")
    return "\n".join(lines)


def upstream_commit(upstream: Path) -> str:
    try:
        return subprocess.check_output(
            ["git", "-C", str(upstream), "rev-parse", "HEAD"],
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
    except (OSError, subprocess.CalledProcessError):
        return "unknown"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--upstream",
        type=Path,
        default=Path(".xidel-upstream"),
        help="checkout of deep-soft/xidel containing tests/tests.sh",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=Path("tests/support/upstream_cases.rs"),
        help="generated Rust file",
    )
    parser.add_argument(
        "--known-gaps",
        type=Path,
        default=Path("tools/known_gaps.json"),
        help="JSON list of known local incompatibilities",
    )
    parser.add_argument(
        "--known-gaps-network",
        type=Path,
        default=Path("tools/known_gaps_network.json"),
        help="JSON list of known network-case incompatibilities",
    )
    parser.add_argument(
        "--known-gaps-file-module",
        type=Path,
        default=Path("tools/known_gaps_file_module.json"),
        help="JSON list of known file-module incompatibilities",
    )
    args = parser.parse_args()

    tests_dir = args.upstream / "tests"
    test_script = tests_dir / "tests.sh"
    file_script = tests_dir / "tests-file-module.sh"
    for required in (test_script, file_script):
        if not required.is_file():
            raise SystemExit(f"missing upstream test script: {required}")

    known_gaps_by_class = {
        "Local": load_known_gaps(args.known_gaps),
        "Network": load_known_gaps(args.known_gaps_network),
        "FileModule": load_known_gaps(args.known_gaps_file_module),
    }
    cases = build_cases(test_script, "tests.sh", "T")
    cases += build_cases(file_script, "tests-file-module.sh", "F")

    seen_ids = set()
    class_by_id = {}
    for case in cases:
        if case["id"] in seen_ids:
            raise SystemExit(f"duplicate case id: {case['id']}")
        seen_ids.add(case["id"])
        class_by_id[case["id"]] = case_class(case)
        if not (tests_dir / "output" / case["name"]).is_file():
            raise SystemExit(f"missing fixture for {case['id']} ({case['name']})")

    known_ids = set()
    for class_key, gap_map in known_gaps_by_class.items():
        for cid, (name, _reason) in gap_map.items():
            if cid not in seen_ids:
                raise SystemExit(f"known-gap id not present in upstream tests: {cid} ({name})")
            if class_by_id[cid] != class_key:
                raise SystemExit(
                    f"known-gap class drift for {cid} ({name}): expected {class_key}, "
                    f"found {class_by_id[cid]}"
                )
            if cid in known_ids:
                raise SystemExit(f"known-gap id appears in multiple files: {cid}")
            known_ids.add(cid)

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(
        render_cases(cases, known_gaps_by_class, upstream_commit(args.upstream)),
        encoding="utf-8",
        newline="\n",
    )

    counts = {"Local": 0, "Network": 0, "FileModule": 0}
    for case in cases:
        counts[case_class(case)] += 1
    known_counts = {key: len(value) for key, value in known_gaps_by_class.items()}
    print(
        f"wrote {args.out}: total={len(cases)} "
        f"local={counts['Local']} (known gaps={known_counts['Local']}, "
        f"active={counts['Local'] - known_counts['Local']}) "
        f"network={counts['Network']} (known gaps={known_counts['Network']}, "
        f"active={counts['Network'] - known_counts['Network']}) "
        f"file-module={counts['FileModule']} (known gaps={known_counts['FileModule']}, "
        f"active={counts['FileModule'] - known_counts['FileModule']})"
    )


if __name__ == "__main__":
    main()
