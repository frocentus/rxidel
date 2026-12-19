# Project guide

[Documentation index](../README.md) · [User guide](../user/README.md)

This guide is for contributors, maintainers and readers who want to understand
how the Rust implementation is structured and how compatibility is measured.

| Page | Contents |
| --- | --- |
| [Overview](overview.md) | What rxidel is, goals/non-goals, upstream relationship and current status |
| [Architecture](architecture.md) | Module responsibilities, CLI/program model, page-centric execution, DOM/value model, query/CSS/pattern/multipage engines and output pipeline |
| [Compatibility](compatibility.md) | Measurement method, compatibility matrix, known gaps, behavioral differences and inert compatibility options |
| [Testing](testing.md) | CLI tests, converted upstream suite, report, case conversion and maintenance workflows |
| [Benchmarking](benchmarking.md) | Sequential performance comparison against Xidel 0.9.8, repeated samples, confidence intervals and baseline results |
| [Development](development.md) | Build prerequisites, dependencies, source layout, extension points, debugging and release checklist |
| [Upstream sources](upstream-sources.md) | Every upstream page consulted and how its concepts map into this documentation |
| [Upstream issue triage](upstream-issues.md) | Snapshot of open upstream issues, relevance to rxidel and decisions |
| [Feature roadmap](roadmap.md) | Missing functionality, effort/value estimates, priorities and recommended sequence |
| [XML security audit](xml-security-audit.md) | Parser/DTD/XXE/DoS/injection review, secure defaults, residual risks and security regression tests |

## Short status

- Rust implementation, GPL-3.0-or-later, version `0.1.0`.
- Binaries: `rxidel` and `xidel`.
- Upstream tests converted: **534 cases**.
- Local: **462 / 462 (100.00%)**, with **0 known gaps**.
- Network (loopback mock): **37 / 37 (100.00%)**, with **0 known gaps**.
- File module (portable temp workspace): **35 / 35 (100.00%)**, with **0 known gaps**.
- Overall: **534 / 534 (100.00%)**, with **0 known gaps** and **0 unexpected active failures**.
- Current test run: `cargo test` — 17 CLI integration tests, 15 documentation-example tests, 1 documentation-integrity test, 3 loopback-HTTP tests, 5 Stage 2 language tests, 5 Stage 3 HTTP/CLI/output tests, 17 Stage 4 pattern/template/file-module/performance-regression tests, 1 upstream-issue regression test, 2 compatibility test functions and 6 XML security tests (72 test functions total).
- Stage 3: request timeout, bounded retry rules, CA trust options, `--in-place`, configurable `--output-node-indent` width and four fixed network fixtures.
- Stage 4: all 35 file-module cases pass, plus pattern semantics/commands, multipage catch/request-object cases and the related multipage/local features (Stage 4 closed at 25/37 network and 522/534 overall).
- Network follow-up: the remaining 12 network cases were reassessed and fixed (request identity, bracket-scoped HTTP options, extended-string request fields, deterministic multipart serialization and node-aware final newlines); the corpus now matches 534/534 (100.00%) with no known gaps.

See [Testing](testing.md) for the exact baseline and commands, and
[Compatibility](compatibility.md) for the compatibility matrix and remaining
limitations outside the measured corpus.

[Back to documentation index](../README.md)
