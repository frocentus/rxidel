# CLI and globals reference

[Documentation index](../README.md) · [User guide](README.md) · [Previous: Function reference](functions.md) · [Next: FAQ and caveats](faq.md)

This is the command-line reference for the Rust implementation. For a
task-oriented introduction, start with [Getting started](getting-started.md).

## Invocation

```text
rxidel [OPTIONS] <input>... [EXTRACTION/FOLLOW OPTIONS]
```

Two equivalent binaries are built: `rxidel` and `xidel`. Options may be
written as `--option value` or `--option=value`; short options include `-e`,
`-f`, `-d`, `-F`, `-H`, `-X`, `-A`, `-s` and `-q`. `--` ends option parsing.

Information options:

| Option | Effect |
| --- | --- |
| `-h`, `--help`, `--usage` | Print the built-in help and exit with status 0 |
| `--version` | Print the version and exit with status 0 |

Other environment and argument conventions:

- `XIDEL_OPTIONS` is split shell-style and prepended to the explicit
  arguments. Example: `XIDEL_OPTIONS="--silent --color=never"`.
- `[` and `]` must be separate arguments. They group operations; see
  [grouping and order](following.md#grouping-and-order).
- A positional file ending in `.xq` or `.xquery` is read as an XQuery
  expression and its directory becomes the base for relative imports.
- Long/short options that take values also accept an attached short value
  (for example `-e//title` or `-e=//title` in shells that allow it).

## Input options

| Option | Meaning |
| --- | --- |
| positional `INPUT` | URL, file, `-`, inline data, or `.xq`/`.xquery` query file |
| `--input DATA`, `--data DATA` | Add an input explicitly |
| `--input-format FMT` | `auto`, `html`, `xml`, `xml-strict`, `json`, `json-strict`, `text` |
| `--stdin-encoding ENC` | Decode piped stdin using ENC (for example `utf-16le` or `latin1`) before it is used as input, expression or request data |
| `--xml` | Set input format to XML and output format to XML |
| `--html` | Set input format to HTML and output format to HTML |
| `--ignore-namespaces` | Ignore namespace URIs when parsing/matching XML names |
| `--` | Treat all following arguments as positional inputs |

`--input-format` and `--xml`/`--html` are sticky; if they are not followed by
another input they apply to the preceding input. `--ignore-namespaces` changes
the runtime's name-matching behavior for the whole run.

Input classification:

1. `-` is stdin.
2. `http://` and `https://` are fetched over HTTP(S).
3. `file://` reads a local file URL.
4. An existing local path reads that file.
5. Inline data is detected when it starts with `<`, `{`, `[` or `"`, when it
   looks non-path-like, or when it contains whitespace.
6. A bare value containing `.` may be retried as `http://<value>` when it is
   not an existing file.

### Input formats

| Format | Behavior |
| --- | --- |
| `auto` | Detect JSON, HTML, XML or text |
| `html` | HTML5 parsing; inserts optional HTML structure and normalizes names |
| `xml` | Tolerant XML parsing; malformed input falls back to a fragment parser |
| `xml-strict` | Strict XML parsing; malformed XML/missing end tags fail |
| `json` | JSON with a liberal fallback for comments/trailing commas |
| `json-strict` | Strict JSON; invalid input fails |
| `text` | Raw string input |

Automatic detection uses a JSON content type, a `.json` path hint and validity
for JSON; an HTML doctype, `<html>` or known HTML root for HTML; other markup
for XML; and text otherwise. Body decoding tries BOM, explicit charset, XML
declaration, HTML meta charset, UTF-8 and a Windows-1252 fallback.

## Extraction options

| Option | Meaning |
| --- | --- |
| `-e EXPR`, `--extract EXPR` | Extract using the current expression kind |
| `-f EXPR`, `--follow EXPR` | Follow targets selected by EXPR |
| `--xpath EXPR` | Extract as XPath |
| `--xquery EXPR` | Extract as XQuery |
| `--css SELECTOR` | Extract as CSS selector |
| `--extract-kind KIND` | Set expression kind: `auto`, `xpath`, `xquery`, `css`, `pattern`, `multipage` |
| `--follow-kind KIND` | Expression kind for follows |
| `--extract-file FILE` | Read extraction expression from FILE (`-` for stdin) |
| `--follow-file FILE` | Read follow expression from FILE (`-` for stdin) |
| `--template-file FILE` | Read a multipage template from FILE (`-` for stdin); selects multipage kind |
| `--template-action NAME[,NAME...]` | Select multipage action(s); append `?` for optional actions |
| `--extract-exclude NAMES` | Exclude assignment names from output (comma-separated; default `_follow`) |
| `--extract-include NAMES` | Include only these assignment names in output |
| `--follow-exclude NAMES` | Exclude named pattern variables from follow targets |
| `--follow-include NAMES` | Follow only named pattern variables (when the list is non-empty) |
| `--follow-level N` | Maximum follow depth (default effectively unlimited; `0` disables following) |
| `--allow-repetitions` | Do not deduplicate previously visited pages |
| `--download DEST` | Download the current/preceding followed page(s) to DEST |

Expression kind selection:

- `auto` treats expressions starting with `<` as patterns; otherwise tries
  XPath/XQuery, then CSS.
- `--xpath2`/`--xpath3`/`--xpath3.0`/`--xpath3.1`, `--xquery1`/`--xquery3`/
  `--xquery3.0`/`--xquery3.1` select the corresponding strict syntax mode
  (1.0/3.0/3.1) and share the same parser/evaluator. Plain `--xpath` and
  `--xquery` keep Xidel extensions enabled.
- `--extract-kind` aliases include `xpath2`, `xpath3`, `xpath3.0`, `xpath3.1`,
  `xpath3.0+`, `xpath3.1+`, `xquery1.0`, `css3`, `pattern`, `patterns`,
  `template`, `templates`, `html`, `xml`, `html-pattern` and `multipage`.

`--extract-kind`, `--follow-kind`, `--template-action`, `--extract-exclude`,
`--extract-include`, `--follow-exclude`, `--follow-include` and
`--follow-level` are modifier options: they affect following operations, or the
immediately preceding extraction/follow if no later one exists.

### Multipage templates

Multipage templates are selected explicitly with `--template-file` or
`--extract-kind=multipage`. Inline `<action>` expressions are not
auto-detected as multipage. See [Multipage templates](multipage.md) for the
supported action element subset and its limitations.

## HTTP options

| Option | Meaning |
| --- | --- |
| `-d DATA`, `--post DATA` | URL-encoded POST body. A leading `&` appends; empty DATA sends an empty-body POST; `-` reads the body from stdin (trailing line break stripped); sticky across inputs |
| `-F FIELD`, `--form FIELD` | Multipart field: `name=value`, `name=@file`, or `name=<file`; optional `;type=...`, `;filename=...` |
| `-X METHOD`, `--method METHOD` | HTTP method; defaults to GET, or POST when body/form data is present; `-` reads the method from stdin |
| `-H "NAME: value"`, `--header "NAME: value"` | Add a request header; empty value clears headers |
| `-A UA`, `--user-agent UA` | User-Agent |
| `--proxy URL` | HTTP proxy |
| `--no-check-certificate` | Accept invalid TLS certificates |
| `--ca-certificate FILE` | Trust a PEM bundle or single DER certificate file |
| `--ca-directory DIR` | Trust `.pem`, `.crt`, `.cer` and `.der` certificate files in DIR |
| `--timeout SECONDS` | Total request timeout in seconds (fractional values allowed); the connect timeout is capped by it |
| `--load-cookies FILE` | Load cookies from a Netscape HTTP Cookie File (curl format; supports `#HttpOnly_`, Secure, path, subdomain flags and expiry) |
| `--save-cookies FILE` | Save the cookie jar after a successful run as a Netscape HTTP Cookie File |
| `--print-received-headers` | Print response headers to stderr |
| `--error-handling RULES` | Comma-separated `CODE=ACTION` rules with actions `accept`, `retry`, `skip`, `abort` or `ignore`; first match wins, `x` is a digit wildcard and `*` matches any code |
| `--compressed` | Accepted for compatibility; no effect (decompression is built in) |
| `--wait SECONDS` | Delay between retry attempts; general inter-follow delay is not implemented |
| `--raw-url` | Accepted for compatibility; no effect |

The HTTP client follows redirects and shares an in-memory RFC 6265 cookie jar
across inputs, follows and `x:request` calls. Defaults are 30 seconds for
connection establishment and 120 seconds total; `--timeout SECONDS` overrides
the total and caps the connect timeout. Retry rules are bounded to three
retries (four attempts) per request and also cover transport failures, using
`-3` for timeouts and `-1` for other transport errors in `error-handling`.
A request object or `x:request()` may also set `timeout`, `ca-certificate` and
`ca-directory`.

POST/form data replacement across multiple inputs follows the Xidel rules:
after an input has consumed body data, a new `-d`/`-F` starts a new body;
without a new option the previous body is reused; `-d "&..."` explicitly
appends. HTTP option state is scoped to bracket groups. `{expression}` segments
in request URLs, methods, headers, POST data and form fields are expanded when
the request is prepared. Identical requests are deduplicated by URL, method,
body, headers and multipart parts. `--post ""` sends POST with an empty body,
and `--post -`/`--method -` read their values from stdin without treating that
stdin as an implicit input.
See [Following, grouping and HTTP](following.md#http-request-options).

## Output options

| Option | Meaning |
| --- | --- |
| `--output-format FMT` | `adhoc` (default), `xml`, `html`, `xml-wrapped`, `json-wrapped`, `bash`, `cmd` |
| `--output-node-format FMT` | `text`, `xml`, `html` (alias `--printed-node-format`) |
| `--output-node-indent[=N]` | Pretty-print XML/HTML node output; optional numeric width in the `=` form (default 2 spaces) |
| `--in-place` | Replace local input files with the rendered output; URL inputs are rejected and records without a file source go to stdout |
| `--printed-json-format FMT` | `compact` or `pretty` layout for JSON objects/arrays in adhoc output |
| `--output-separator TEXT` | Separator between output items (default newline) |
| `--output-header TEXT` | Raw XML/HTML outer header (replaces default wrapper) |
| `--output-footer TEXT` | Raw XML/HTML outer footer |
| `--output-declaration TEXT` | Replace XML/HTML declaration (e.g. `<?xml?>`) |
| `--print-type-annotations` | Show explicit constructor type annotations; broader type metadata is partial |
| `--hide-variable-names` | Omit `name := ` prefixes |
| `--default-variable-name NAME` | Unnamed result label (default `result`) |
| `--print-variables VALUE` | `condensed-log` (default), `log`, or `final` (keep only each variable's last assignment per record) |
| `--output-encoding ENC` | Encode output as `utf-8`, `latin1`, `utf-16le`, `utf-16be`, or `windows-1252`/`oem`; the XML declaration follows the encoding |
| `--output-key-order MODE` | Accepted for compatibility; currently no effect |
| `--color MODE` | Accepted for compatibility; currently no effect |
| `-s`, `--silent`, `-q`, `--quiet` | Suppress diagnostics/warnings |
| `--verbose` | Extra diagnostics |

The default adhoc JSON layout, pattern labels, bash/cmd quoting, XML wrappers
and node formatting are described in [Output and variables](output.md).

## Query, module and JSON options

| Option | Meaning |
| --- | --- |
| `--variable NAME[=VALUE][,...]` | Set a query variable; without `=VALUE`, read from the environment |
| `--module [PREFIX=]FILE` | Load an XQuery module before running |
| `--module-path DIR` | Add a module search path |
| `--ignore-namespaces` | Ignore XML namespaces when matching names |
| `--xmlns PREFIX=URI[,PREFIX=URI...]` | Seed namespace bindings for expressions and constructors |
| `--json-mode MODE` | `standard`, `jsoniq`, `unified` (default), `deprecated` |
| `--no-json-literals` | Disable bare `true`/`false`/`null` literals |
| `--no-json-literals=false` | Explicitly re-enable bare JSON literals |
| `--strict-type-checking` | Reject implicit string/boolean/node-to-number conversions in arithmetic (`"1" + 2` raises XPTY0004) |
| `--no-json` | Disables JSON object literals, `[...]` array literals and bare JSON literals in expressions |
| `--dot-notation VALUE` | `on`, `off` or `unambiguous`: enable/disable Xidel `object.property` access |
| `--no-dot-notation` | Disable Xidel dot-notation access |
| `--no-extended-strings` | Disable `x"..."` extended string literals |
| `--no-extended-json` | Disable slash property access on JSON object/array literals such as `{"a":1}/a` |
| `--disable-no-extended-json` | Accepted for compatibility; no effect |
| `--only-json-objects`, `--strict-namespaces`, `--no-optimizations`, `--deprecated-string-options`, `--deprecated-trim-nodes` | Accepted compatibility flags; currently no effect |
| `--debug-arguments`, `--trace`, `--trace-stack`, `--trace-context` | Accepted compatibility/debug flags; currently no effect |

### JSON modes

| Mode | Nulls from JSON input | Object literal | Array literal |
| --- | --- | --- | --- |
| `unified` (default) | Empty sequence | Standard map/array values; sequences preserved | One member per expression sequence |
| `standard` | Empty sequence | Standard map/array values | One member per expression sequence |
| `jsoniq` | Null item (`jn:null()`) | Single item per property; empty → null, multiple → array; nodes copied | Flattens item sequences into individual members; nodes copied |
| `deprecated` | Null item (`jn:null()`) | Sequences preserved | Flattens item sequences into members |

Bare JSON literals are disabled by default in `standard` mode and enabled in
the other modes unless `--no-json-literals` is supplied. Standard mode also
rejects dot/slash shorthand after object/array literals. The `json()`,
`parse-json()` and `jn:parse-json()` helpers differ slightly in null
representation; see [JSON and JSONiq](querying.md#json-and-jsoniq).

## Compatibility-only options

The following options are accepted so existing Xidel command lines do not fail,
but they are not currently implemented or have no observable effect:

- `--compressed`
- `--raw-url`
- `--output-key-order MODE`
- `--color MODE`
- `--disable-no-extended-json`, `--only-json-objects`,
  `--strict-namespaces`, `--no-optimizations`, `--deprecated-string-options`,
  `--deprecated-trim-nodes`, `--debug-arguments`, `--trace`,
  `--trace-stack`, `--trace-context`

`--load-cookies` and `--save-cookies` use curl's Netscape HTTP Cookie File
format. Lines beginning with `#HttpOnly_` are treated as cookies rather than
comments, and non-tab/comment lines are ignored. Cookies are held in the same
store used by the HTTP client, so cookies received through redirects, follows,
or `x:request` can be saved and reused.

## Variables available to expressions

These globals are set for each loaded page:

| Variable | Description |
| --- | --- |
| `$raw` | Original input text |
| `$url` | Final URL or local path |
| `$host` | Host part of `$url` |
| `$path` | Path part of `$url` |
| `$json` | Parsed JSON sequence for JSON pages |
| `$headers` | Response headers as `Name: value` strings |
| `_follow` | Special follow-control variable (excluded from output by default) |

`_follow` is not a normal page global; it is populated by extraction
assignments and consumed by the next follow. `$result` is not a fixed global;
the default output label is controlled by `--default-variable-name` (default
`result`), while multipage patterns use `_result`.

## Exit codes and diagnostics

- `0`: success.
- `1`: execution error (query error, failed input, failed extraction, etc.).
- `2`: command-line parse error.

`--silent`/`-s`/`-q` suppresses warnings. `--verbose` adds diagnostics.
`--print-received-headers` writes response headers to stderr.
`--save-cookies` writes the cookie jar after successful execution.

## Related pages

- [Getting started](getting-started.md)
- [Following, grouping and HTTP](following.md)
- [Output and variables](output.md)
- [Function reference](functions.md)
- [FAQ and caveats](faq.md)
- [Compatibility](../project/compatibility.md)

[Back to documentation index](../README.md)
