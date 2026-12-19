# Upstream Xidel test corpus

This directory contains the input data and expected-output fixtures from the
Xidel project's `tests/` directory:

- Upstream repository: <https://github.com/deep-soft/xidel>
- Upstream commit: `601e6b239a84b73e833302044db467013110b738`
- License: GPL-3.0-or-later (see the repository root `COPYING`)

The upstream shell runner files (`tests.sh`, `tests-file-module.sh`, `test.sh`
and the other top-level `*.sh` scripts) are intentionally not included. Their
test invocations were converted into the data file
`tests/support/upstream_cases.rs` by `tools/convert_upstream_tests.py`. The
corpus keeps the same directory layout (`tests/a.xml`, `tests/output/...`) so
the original relative paths and expected-output names can be used; network and
file-module cases are adapted by the harness to local endpoints and a temporary
workspace.

`tests/upstream_compat.rs` runs all converted cases and compares stdout with
the corresponding fixture using the upstream runner's `--strip-trailing-cr`
semantics. Network cases are redirected to a loopback HTTP mock, and
file-module cases run in a temporary workspace with portable substitutions for
the upstream `/tmp/xidel/file/test` paths and host-platform output differences.

The generated report is written to `target/upstream-compat-report.md`.
