# Upstream issue triage

[Documentation index](../README.md) · [Project guide](README.md) · [Compatibility](compatibility.md) · [Testing](testing.md)

This page records a triage of the open issue tracker of the original Xidel
project, checked on **2026-12-18**. Open upstream issues are not automatically
bugs in rxidel: many are feature requests, packaging/platform requests, or
reports against the Free Pascal implementation and its upstream test harness.

At the time of the audit:

- [`deep-soft/xidel`](https://github.com/deep-soft/xidel/issues) — the repository
  named as the rewrite source — had **0 open issues**.
- [`benibela/xidel`](https://github.com/benibela/xidel/issues) — the official
  upstream project — had **26 open items**: 24 issues and 2 pull requests.

The triage below covers all 26 open items. It is a snapshot; re-check the
tracker before treating it as current.

## Summary

- **Fixed during this audit:** #126 Netscape HTTP Cookie File support. Cookie
  loading and saving now share the HTTP client's RFC 6265 cookie store and
  round-trip `#HttpOnly_`, Secure, path, subdomain and expiry fields.
- **Verified as already handled:** #86 (headers and Cookie headers on follows),
  #119 (`--error-handling` for 404 bodies), #124 (`contains()` with duplicate
  attributes) and #118 (cookies from `x:request` reused by later requests).
  Regression coverage was added or already existed.
- **Relevant, unresolved upstream design issue:** #62 (raw XML output for an
  attribute node). rxidel's behavior is documented rather than changed.
- **Upstream feature requests not implemented in this fork:** #54, #78, #113
  and #127. These broaden the tool beyond the current compatibility target;
  they are not regressions against the implemented CLI. Stage 3 implemented
  #80 (`--in-place`), #99 (request timeout), #100 (indent width) and #104
  (bounded retry rules).
- **Not applicable to rxidel:** upstream build, packaging, website and
  platform failures (#41, #75, #92, #115, #121, #122, #125), upstream
  dependency/build housekeeping (#65, #97) and upstream pull requests. #67 and
  #101 are documentation topics; the current guides already cover the former
  and do not claim PCRE semantics for `x:extract()`.

## Issues that are relevant and handled

| Issue | Relevance | Resolution / coverage |
| --- | --- | --- |
| [#86](https://github.com/benibela/xidel/issues/86) — Cookies header and other headers do not work with follow | Directly relevant to the HTTP follow workflow | rxidel captures command-line request options when a follow is declared, so `-H` headers (including `Cookie:`), method, POST body, User-Agent and the shared cookie jar reach followed requests. The loopback HTTP tests in [`tests/http_local.rs`](../../tests/http_local.rs) cover a custom header, a Cookie header, and method/body/User-Agent inheritance on followed requests. The broader inheritance behavior is noted in the [compatibility guide](compatibility.md#http-approximations). |
| [#119](https://github.com/benibela/xidel/issues/119) — HTML is not returned for a 404 | Directly relevant: status handling is part of the HTTP compatibility surface | rxidel fails on HTTP error statuses by default and supports `--error-handling` accept rules. The error-handling test for a 404 response is in [`tests/http_local.rs`](../../tests/http_local.rs); the behavior is documented in the [following guide](../user/following.md#http-request-options). |
| [#124](https://github.com/benibela/xidel/issues/124) — `contains(@attr, "value")` regression | Directly relevant to XPath compatibility | rxidel's `contains()` accepts attribute/node sequences and does not raise upstream's XPTY0004 regression. [`tests/upstream_issues.rs`](../../tests/upstream_issues.rs) verifies duplicate HTML attributes with `-e` and `--xpath`, plus XML input. |
| [#126](https://github.com/benibela/xidel/issues/126) — Netscape HTTP Cookie File support | Directly relevant: rxidel documents cookie-file options | **Fixed.** `HttpClient` now uses a `cookie_store` instance for request handling, while loading and saving Netscape/curl cookie files with domain/subdomain, path, Secure, expiry and `#HttpOnly_` semantics. [`tests/http_local.rs`](../../tests/http_local.rs) saves an HttpOnly cookie, verifies the file format, and loads it back for a later request. |
| [#118](https://github.com/benibela/xidel/issues/118) — x:request cookies and curl cookie files | Relevant to cookie workflow; partially overlapping #126 | The shared cookie store already lets cookies obtained by `x:request` reach later requests; a regression test was added. Cookie files can now be saved and loaded in curl's format. Direct cookie export to stdout is still not implemented; use `--save-cookies FILE`. |
| [#62](https://github.com/benibela/xidel/issues/62) — Attribute extraction with `--xml` produces confusing output | Relevant to a documented output mode | The upstream design is still unresolved. In rxidel, selecting an attribute through raw XML output emits its text form (for example `rdf:about="..."`) inside the wrapper, not as a standalone element or attribute. This limitation is now called out in the [output guide](../user/output.md#raw-xml-and-html-output); no compatibility-safe rewrite was attempted. |
| [#80](https://github.com/benibela/xidel/issues/80) — in-place JSON updates | Update local data files from query output | **Implemented in Stage 3.** `--in-place` writes rendered output back to the original local input path, groups records per file, rejects URL inputs and leaves files with no output record untouched. [`tests/stage3_features.rs`](../../tests/stage3_features.rs) covers JSON map/assignment updates and multiple files. |
| [#99](https://github.com/benibela/xidel/issues/99) — request timeout option | User-selectable network timeout | **Implemented in Stage 3.** `--timeout SECONDS` sets the total request timeout (and caps connect timeout); request objects and `x:request()` accept a `timeout` property. Covered by the timeout tests in [`tests/stage3_features.rs`](../../tests/stage3_features.rs). |
| [#100](https://github.com/benibela/xidel/issues/100) — value for `--output-node-indent` | Configurable indentation width | **Implemented in Stage 3.** `--output-node-indent[=N]` uses two spaces by default and accepts an inline `=N` width; the flag form remains compatible with the boolean upstream option. Covered by [`tests/stage3_features.rs`](../../tests/stage3_features.rs). |
| [#104](https://github.com/benibela/xidel/issues/104) — `--error-handling` retry | Retry timed-out/failed requests | **Implemented in Stage 3.** Bounded retry/accept/skip/abort/ignore actions, wildcard code matching and transport failures (`-3` timeout, `-1` other) are supported; retries are limited to three and use `--wait` as delay. Covered by [`tests/stage3_features.rs`](../../tests/stage3_features.rs). |

## Feature requests not implemented here

These issues are genuine feature requests or upstream discussions. They are not
failures of the current compatibility target, and implementing them would add
new CLI surface or semantics. They remain candidates for a future release.

| Issue | What is requested | Current rxidel behavior |
| --- | --- | --- |
| [#54](https://github.com/benibela/xidel/issues/54) — EXPath Binary Module | Additional standard functions | Not implemented; use the implemented string/math helpers or a user-defined XQuery function. |
| [#78](https://github.com/benibela/xidel/issues/78) — raw/binary POST | Send arbitrary raw or binary POST bodies | Literal `-d` bodies and multipart `-F` uploads work; there is no raw binary-file body option. |
| [#113](https://github.com/benibela/xidel/issues/113) — tuple downloads | Dynamic download URLs and filenames | `--download` takes a literal destination; extension-string/dynamic destination expressions are not implemented. |
| [#127](https://github.com/benibela/xidel/issues/127) — color scheme configuration | `XIDEL_COLORS`/JSON color customization | `--color` is accepted for compatibility but has no effect; colors are not configurable. |

## Documentation and upstream housekeeping

- [#67](https://github.com/benibela/xidel/issues/67) asks for more XQuery examples.
  The [user guide](../user/README.md) and [querying guide](../user/querying.md)
  now include worked examples; no code change is needed.
- [#101](https://github.com/benibela/xidel/issues/101) reports a documentation
  inaccuracy about PCRE in `x:extract()`. rxidel does not claim PCRE support;
  its regex behavior follows the Rust regex engine.
- [#65](https://github.com/benibela/xidel/issues/65) — Pin Pascal dependencies.
  Rust dependencies are pinned in `Cargo.lock`; the upstream source-layout
  request does not apply.
- [#97](https://github.com/benibela/xidel/pull/97) and
  [#98](https://github.com/benibela/xidel/pull/98) are upstream pull requests
  about submodules and an examples directory. They are not merged upstream and
  are not required for this Rust codebase; documentation and executable tests
  already serve as examples here.

## Environment, packaging and upstream infrastructure

These are not behavioral bugs in the Rust implementation:

- [#41](https://github.com/benibela/xidel/issues/41) — upstream CGI/website 500.
- [#75](https://github.com/benibela/xidel/issues/75) — macOS ARM build artifact.
- [#92](https://github.com/benibela/xidel/issues/92) — Android nightly builds.
- [#115](https://github.com/benibela/xidel/issues/115) — Pascal EAccessViolation
  in an Alpine container.
- [#121](https://github.com/benibela/xidel/issues/121) — legacy Windows 7 TLS
  support; native-tls behavior depends on the platform TLS stack.
- [#122](https://github.com/benibela/xidel/issues/122) — Termux packaging.
- [#125](https://github.com/benibela/xidel/issues/125) — upstream
  `multipageTryHttp` build/test-harness failure on Fedora Asahi; the thread
  points at OpenSSL library discovery, not Rust behavior.

For the current local test counts and commands, see [Testing](testing.md). For
the broader gap list, see [Compatibility](compatibility.md).

[Back to documentation index](../README.md)
