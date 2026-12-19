# Following, grouping and HTTP

[Documentation index](../README.md) · [User guide](README.md) · [Previous: Querying](querying.md) · [Next: Output](output.md)

Extraction reads from the current page. Following selects one or more new
pages and makes them current for subsequent operations. This page explains how
targets are chosen, how pages are visited, how requests are modified and how
the command line is grouped.

## Basic following

```sh
# Extract from one page
rxidel page.html -e //title

# Follow all links in an element selection, then extract from each page
rxidel page.html -f //a -e //title

# The follow expression can use the same expression kinds as extraction
rxidel page.html -f "css('a.next')" -e //title
rxidel page.html -f '<a class="next">{.}</a>?' -e //title
```

A follow expression is evaluated on the current page. Its result can be:

- an element such as `<a>`, `<img>`, `<form>` or a generic element;
- an attribute such as `@href`;
- a string containing an absolute or relative URL;
- a sequence or array of any of the above;
- a request object (see [Request objects](#request-objects-and-forms)).

### Element targets

The target URL is chosen from these attributes:

| Element | Attribute used |
| --- | --- |
| `a`, `area`, `link`, `base` | `href` |
| `img`, `script`, `iframe`, `frame`, `embed`, `source`, `track`, `input`, `audio` | `src` |
| `video` | `src`, or `poster` if no `src` |
| `object` | `data` |
| other elements | `href`, then `src`, then `data`, otherwise the element's string value |

Relative URLs are resolved against the current page URL/path. Follow failures
(for example, a broken link or a 404) are warnings: the page is skipped and the
rest of the pipeline continues. `--silent` suppresses those warnings.

### Forms

A selected `<form>` is submitted using the parameters derived from its
controls. You can also create a request object explicitly:

```xquery
form((//form)[1], {"username": "me", "password": "secret"})
```

`form()` is described under [Request objects and forms](#request-objects-and-forms).

### Visited pages and depth

By default, pages already visited in the run are not loaded again. The identity
is the resolved page URL, or a content identity for inline pages. Use
`--allow-repetitions` to disable deduplication.

`--follow-level N` limits the number of follow levels. A level of `0` disables
following; the default is effectively unlimited. Follow traversal is
depth-first. All targets of one follow step are loaded and marked as visited
before descending into the first one, which makes cycle handling deterministic.

### Downloading followed pages

Attach `--download` after a follow (or inside the same group) to save the
followed pages:

```sh
rxidel start.html -f //a --download pages/
```

If the destination ends in `/` or is an existing directory, the file name is
taken from the URL path (with `index.html` as fallback). Otherwise the
destination is used as a file path. A standalone `--download` operation saves
the current page. A `--download` immediately following a follow attaches to
that follow; otherwise it is a standalone operation on the current page.

## Request objects and forms

A JSON-like object target can control a followed request:

```xquery
{
  "url": "https://example.com/api/items",
  "method": "POST",
  "post": "page=2",
  "headers": {"X-Requested-With": "rxidel"},
  "user-agent": "my-scraper/1.0"
}
```

Recognized request-object fields:

| Field | Meaning |
| --- | --- |
| `url` / `href` | Request URL (or relative URL) |
| `data` / `input` | Inline data when it starts with `<`, `{` or `[`; otherwise a URL |
| `input-format` | Input format for inline data or the fetched page |
| `method` | HTTP method |
| `post` / `body` | POST body string or object (object entries are form-encoded) |
| `headers` / `header` | Object of headers, or strings of the form `Name: value` |
| `user-agent` | User-Agent for this request |
| `form` | Object of multipart/form fields |
| `error-handling` | Per-request error handling rules |
| `timeout` | Total request timeout in seconds |
| `ca-certificate` / `ca-directory` | Additional CA certificate file or directory for this request |

Inline data is useful for chaining generated pages without a server:

```xquery
{"data": "<root><title>Generated</title></root>", "input-format": "xml"}
```

### `form()`

`form(node[, overrides])` builds a GET or POST request from a `<form>`:

```sh
rxidel page.html -f "form((//form)[1], {'user': 'alice', 'passwd': 'secret'})" -e //title
```

The form's `action`, `method` and controls are used. Text inputs, textareas and
select options are collected; disabled controls, unchecked checkboxes/radios
and submit/button/reset/image/file inputs are skipped. The override argument
can be a JSON object, an array of objects, or a URL-encoded string. Overrides
replace matching parameter names and append new ones.

The returned object contains at least `url`, `method` and `post`. For GET, the
parameters are encoded into `url`; for non-GET methods they are placed in
`post`. A form with a multipart `enctype` is marked with a `type` property, but
multipart uploads should be sent using the command-line `--form` option or a
hand-built request where supported.

`request-combine(request, overrides)` modifies an existing request object in a
similar way.

### `x:request()`

An expression can perform an HTTP request directly:

```xquery
x:request({"url": "https://example.com/data", "method": "GET"})
```

The response is an object with fields such as `url`, `headers`, `raw`, `type`,
`status`, `json` and/or `doc` (when the response parses as JSON or a document).
This lets a query make an auxiliary request without changing the current
follow page.

### The `_follow` variable

An extract expression can assign future follow targets to `_follow`:

```sh
rxidel page.html -e 'next := //a[@rel="next"]/@href' -e '_follow := next' -f '.' -e //title
```

Assigning to `_follow` adds its value to the targets of the next follow
expression on that page. Objects assigned to `_follow` use the request-object
fields above and can override request options for that target. `_follow` is
excluded from normal extraction output by default. `--extract-exclude` and
`--extract-include` filter assignment names for output; the default exclusion
list contains `_follow`.

## Grouping and order

The pipeline is order-sensitive. The following examples summarize the usual
patterns.

| Command shape | Effect |
| --- | --- |
| `site1 -e A site2 -e B` | `A` on site1, then `B` on site2 |
| `site1 site2 -e A -e B` | `A` and `B` on both sites |
| `site1 -e A -f links -e B` | `A` on site1; `B` on each followed page |
| `site1 -f links -e A -e B` | `A` and `B` only on followed pages |
| `site1 -e A -e B -f links` | `A` and `B` recursively on site1 and every page reachable by following |
| `site1 [ -f links -e A ] -e B` | `A` on followed pages; `B` again on site1 |

### Processing contexts

Arguments form a tree of processing contexts, matching the upstream command-line
model:

- Inputs before an action share that action. A later input starts a sibling
  context; `site1 -e A site2 -e B` keeps the two pipelines separate.
- A follow creates a child context. Subsequent actions apply to the followed
  pages, not the original page, until the next input or the end of a group.
- An input-only bracket group is a data source: its inputs join the surrounding
  operations, so `site1 -e A [site2]` extracts `A` from both pages.
- A group with actions is applied to the incoming page. Its own inputs are
  processed as well; this is why `site1 [ site2 -e A ]` produces results for
  both pages.
- A follow directly after a closing bracket receives the pages produced by that
  group. A group ending in a follow passes its followed pages to the following
  outer action.
- A trailing follow with no later action repeats the preceding extract/follow
  operations recursively; this implements the documented recursive-follow
  shorthand.

This is why `site1 site2 -e A -e B` applies both expressions to both inputs,
while `site1 -e A site2 -e B` keeps them separate.

### Groups

`[` and `]` must be separate arguments surrounded by spaces:

```sh
rxidel site1.html [ -f //a -e //title ] -e //footer
```

A group with no own inputs is evaluated against the current page and can
follow pages or extract from them. After the group, the original page remains
available for subsequent operations unless the group ended in a follow, in
which case the followed pages feed the outer action. A group with inputs also
processes those inputs, and an input-only group feeds its inputs into the
surrounding actions.

HTTP option state is scoped to the group: `--method`, `--post`, `--form`,
headers and the post/form consumption state set inside `[ ... ]` are restored
at `]`. A `-d` append inside a group therefore modifies the group's copy of the
outer body, while the outer body remains available to later inputs.

Common grouping use cases include following several kinds of links into
different output sections:

```sh
rxidel index.html \
  [ -f '//a[@class="pdf"]' --download pdf/ ] \
  [ -f '//a[@class="img"]' --download img/ ]
```

### Recursive follow

If the command line ends with a follow and no action follows it on that
branch, the preceding extracts and follows repeat on every page reached
recursively. This is why:

```sh
rxidel start.html -e //title -f //a
```

walks the linked site and prints a title for every visited page. If you add an
operation after the follow, only the first generation of followed pages is used
for that operation:

```sh
rxidel start.html -e //title -f //a -e //title
```

The converted upstream grouping and sibling-follow fixtures all pass. If you
find a new ordering combination, reduce it to a small file-based example and
add it to the compatibility fixtures rather than relying on incidental order.

## HTTP request options

These options modify requests made by positional inputs. A follow captures the
current request settings when it is declared, so its followed requests use the
same method, POST/form body, headers, User-Agent and proxy unless the follow
target object overrides them. `x:request` uses only the properties in its own
request object, not these command-line options.

### POST data

```sh
rxidel -d "a=b" https://example.com/
rxidel -d "a=b" -d "c=d" https://example.com/   # body "a=b&c=d"
```

`-d` / `--post` data is sticky across inputs. A value starting with `&` appends
to the previous data instead of replacing it. An empty value sets a body with
empty content, so the request is still POST with an empty body. After an input
consumes the data, a new `-d` value starts a new body for the next input; a
second input without a new `-d` reuses the previous body.

`{expression}` segments in the request URL, method, headers, POST data and
form fields are extended-string expressions evaluated when that request is
prepared. They can use variables assigned by earlier extractions, for example
`--post 'data={$v}'` after `-e 'v:=/foo'`.

Requests are deduplicated by URL, method, body data, headers and multipart
parts. An identical repeated request is skipped, while the same URL with a
different method or body is a distinct request and is processed.

`--post -` reads the body from stdin and `--method -` reads the method from
stdin; a trailing line break is stripped from the stdin value. When either is
used, that stdin is not also added as an implicit input page.

### Multipart forms and uploads

```sh
rxidel -F "name=value" -F "file=@local.txt;type=text/plain" https://example.com/upload
rxidel -F "note=<local.txt" https://example.com/upload
```

`--form` / `-F` fields use `name=value`. `name=@file` uploads the file;
`name=<file` uploads the file content as a normal field. The optional suffixes
`;type=...` and `;filename=...` set the part's content type and file name.
Without `;filename=...`, an uploaded file part uses the path as supplied,
matching upstream Xidel. `-F` fields follow the same replacement rules as POST
data when combined with multiple inputs.

### Methods, headers and other request settings

| Option | Effect |
| --- | --- |
| `-X`, `--method METHOD` | Request method (default GET, or POST when `-d`/`-F` is present) |
| `-H`, `--header "Name: value"` | Add a request header; an empty value clears headers |
| `-A`, `--user-agent UA` | Set the User-Agent header |
| `--proxy URL` | Use an HTTP proxy |
| `--no-check-certificate` | Accept invalid TLS certificates (use with care) |
| `--ca-certificate FILE` | Trust a PEM bundle or DER certificate file |
| `--ca-directory DIR` | Trust certificate files in DIR (`.pem`, `.crt`, `.cer`, `.der`) |
| `--timeout SECONDS` | Total request timeout (fractional seconds allowed; also caps connect timeout) |
| `--load-cookies FILE` | Load a Netscape HTTP Cookie File before requests |
| `--save-cookies FILE` | Save the cookie jar after a successful run |
| `--print-received-headers` | Print response headers to stderr |
| `--error-handling RULES` | Accept, retry, skip or abort selected HTTP errors |

Requests follow redirects (up to the client limit) and keep cookies in a shared
in-memory RFC 6265 cookie jar. Cookies can be loaded from and saved to curl's
Netscape HTTP Cookie File format, including `#HttpOnly_` lines, Secure cookies,
paths, subdomain flags and expiry times. The default timeout is 120 seconds
(30 seconds for connect); `--timeout SECONDS` overrides the total and caps the
connect timeout. `--wait SECONDS` adds a delay between retry attempts.

Unlike upstream Xidel 0.9.9 (issue
[#86](https://github.com/benibela/xidel/issues/86)), command-line headers,
Cookie headers and other request options captured by a follow are applied to
the followed request. A follow target object can supply a different method,
body or headers for that particular target.

HTTP statuses `400` and above are normally errors. `--error-handling` can accept
them, for example:

```sh
rxidel --error-handling "404=accept,4xx=accept,xxx=accept" page.html -e //title
```

Rules are comma-separated `PATTERN=ACTION` pairs. Actions are `accept`, `retry`,
`skip`, `abort` and `ignore`; the first matching rule wins. A pattern can be an
exact code, use `x` as a digit wildcard (`404`, `4xx`, `xxx`), use `4*`, or be
`*` for any code. `retry` also applies to transport failures using the codes
`-3` (timeout) and `-1` (other failures), so `--error-handling=-3=retry` retries
timed-out requests. Retries are bounded to three retries (four attempts) and
use `--wait` as the delay. `skip` silently drops the page and `abort` fails.

### Compatibility-only HTTP options

`--compressed` and `--raw-url` are accepted by the parser for compatibility
with Xidel command lines. In this build they currently have no effect; use
request objects/headers when you need explicit control. See the
[CLI reference](reference.md#compatibility-only-options) for the complete list.

## HTTP diagnostics example

```sh
rxidel https://example.com -f //a --print-received-headers -e //title
```

Response headers are written to stderr, while extracted values remain on
stdout. `--silent` does not hide extracted data, only diagnostics/warnings.

## Further reading

- [CLI and globals reference](reference.md)
- [Multipage templates](multipage.md)
- [Output and variables](output.md)
- [Upstream readme: recursion, argument order and grouping](https://www.videlibri.de/xidel_readme.txt)

[Back to documentation index](../README.md)
