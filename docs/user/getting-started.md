# Getting started

[Documentation index](../README.md) · [User guide](README.md) · [Next: Querying](querying.md)

This page gets you from a fresh build to useful extractions. It explains how
`rxidel` identifies inputs, how the left-to-right pipeline works and how to
read its output.

## Build and install

`rxidel` is a Rust package. From the repository root:

```sh
cargo build --release
```

This produces two equivalent binaries:

- `target/release/rxidel`
- `target/release/xidel`

You can put either one on your `PATH`, or install both with:

```sh
cargo install --path .
```

The examples in this guide use `rxidel`. The alias `xidel` is provided for
scripts that expect the original command name.

Check the build:

```sh
rxidel --version
rxidel --help
```

`--help` prints the complete built-in option summary. The
[CLI reference](reference.md) explains the options and their interactions.

## A first query

Run a query against inline HTML without creating a file:

```sh
rxidel '<html><head><title>Example</title></head><body><a href="https://example.org">home</a></body></html>' -e //title
```

Output:

```text
Example
```

The same idea works with a URL or a local file:

```sh
rxidel https://example.org -e //title
rxidel page.html --xpath '//a/@href'
```

Input can also be JSON:

```sh
rxidel '{"items":[{"name":"one"},{"name":"two"}]}' -e '$json("items")()("name")'
```

Output:

```text
one
two
```

And you can follow links and query the linked pages:

```sh
rxidel page.html -f //a -e //title
```

## The pipeline model

Read the command line from left to right. Pages and operations form a chain:

- An **input** loads a page.
- An **extract** (`-e` / `--extract`) runs an expression against the current
  page and produces output.
- A **follow** (`-f` / `--follow`) selects one or more links/requests, loads the
  selected pages and makes those pages current for the following operations.
- A **group** (`[ ... ]`) contains operations that should not change the page
  used after the group.

For example:

```sh
# Extract from both inputs
rxidel site1.html site2.html -e //title

# Extract from site1, then from every page linked by site1
rxidel site1.html -e //title -f //a -e //title

# Extract from every linked page, but not from site1 itself
rxidel site1.html -f //a -e //title

# Follow inside a group, then return to the original page afterwards
rxidel site1.html [ -f //a -e //title ] -e //footer
```

A trailing follow is special: when a batch is `-e ... -f ...` with no operation
after the follow, the preceding extracts repeat recursively as links are
followed. See [Following, grouping and HTTP](following.md) for the exact rules.

Leading extraction options before the first input are accepted as shorthand and
moved after the first contiguous input run, so these are equivalent:

```sh
rxidel -e //title page.html
rxidel page.html -e //title
```

Batching and bracket grouping have exact rules of their own; see the
[following guide](following.md#grouping-and-order).

## Inputs

### Positional inputs

A positional argument is interpreted as:

| Form | Behavior |
| --- | --- |
| `https://...` or `http://...` | Fetch over HTTP(S) |
| `file:///path` | Read a local file URL |
| An existing local path | Read the file |
| `-` | Read stdin |
| Literal starting with `<`, `{`, `[`, or `"` | Parse as inline markup/JSON/text data |
| Text that looks path-like with no matching file | Usually treated as a literal if it does not look like a host; otherwise may be tried as a host |
| A file ending in `.xq` or `.xquery` | Read the file as an XQuery expression at that position |

`--input DATA` / `--data DATA` can be used instead of a positional input.
`--` ends option parsing; everything after it is treated as positional input,
which is useful for file names beginning with `-`.

Multiple inputs can be given in one command. How operations are attached to
them is described under [grouping and order](following.md#grouping-and-order).

### stdin

There are several stdin workflows:

```sh
# Explicit stdin input
cat page.html | rxidel - -e //title

# Piped stdin with no input argument is used implicitly
cat data.json | rxidel -e '($json).name'

# Read the extraction expression itself from stdin
printf '//title' | rxidel page.html -e -

# Read a template or follow expression from stdin
rxidel page.html --extract-file -
rxidel page.html --follow-file -
```

When stdin supplies an expression or template, it is not also used as an
implicit input. The CLI reads non-interactive stdin eagerly; if you need
interactive line-by-line reading from inside a query, use `read()` only with an
interactive terminal (see [FAQ and caveats](faq.md)).

`XIDEL_OPTIONS` can supply default options before the command-line arguments:

```sh
export XIDEL_OPTIONS="--silent"
rxidel page.html -e //title
```

The variable is split with shell-like quoting and prepended to the arguments.

## Detecting and selecting input formats

`--input-format` selects how the current input is parsed. The accepted values
are `auto`, `html`, `xml`, `xml-strict`, `json`, `json-strict` and `text`.

| Format | Behavior in rxidel |
| --- | --- |
| `auto` | Detects JSON objects/arrays, HTML, XML or text |
| `html` | Parses with the HTML5 parser; missing structural tags may be added |
| `xml` | Tries tolerant XML parsing, falling back to a fragment parser when malformed XML is detected |
| `xml-strict` | Strict XML parsing; malformed input is rejected |
| `json` | JSON parsing with a liberal fallback for comments/trailing commas |
| `json-strict` | Strict JSON parsing; invalid JSON is an error |
| `text` | Keep the input as plain text |

Auto-detection works roughly as follows:

1. Content that starts with `{` or `[` is treated as JSON when it parses as
   JSON, comes from a `.json` path, or is served with a JSON content type.
2. Markup starting with `<!DOCTYPE html>` or `<html>` is HTML.
3. Other markup is HTML when the detected root tag is a known HTML element,
   otherwise it is XML.
4. Everything else becomes text.

Inputs are decoded using a BOM, an explicit charset, the XML declaration, an
HTML meta charset, UTF-8 validity, and finally a Windows-1252 fallback. XML
input can contain internal DTD entity declarations. HTML parsing follows HTML5
behavior, including implicit `html`/`head`/`body`/`tbody` elements; this is why
an XPath for table rows is usually written `//table//tr` rather than
`//table/tr`.

`--input-format` is a sticky option: it affects following inputs (or, if no
following input exists, the immediate preceding input). The shortcuts `--xml`
and `--html` select both the input and output format.

## Page globals

Every loaded page makes the following variables available to expressions:

| Variable | Value |
| --- | --- |
| `$raw` | Unparsed input text |
| `$url` | Request URL (after redirects) or local path |
| `$host` | Host part of `$url` |
| `$path` | Path part of `$url` |
| `$json` | Parsed JSON value, when the page is JSON |
| `$headers` | Response headers as `Name: value` strings |

For JSON pages, the parsed top-level value is also the context item (`.`).
`$json` may represent a sequence of top-level JSON values depending on the
selected `--json-mode`; see [JSON modes](reference.md#json-modes).

These globals are refreshed for each page loaded by an input or a follow.

## First output

The default output format is `adhoc`: values are printed one per line, and
named assignments are printed as `name := value`.

```sh
rxidel '<x><a>1</a></x>' -e 'title:=//a' -e 'links:=//a/text()'
```

```text
title := 1
links := 1
```

Use `--output-format` for another representation:

```sh
rxidel page.html -e '<a>{.}</a>*' --output-format json-wrapped
rxidel page.html -e '<a>{.}</a>*' --output-format xml-wrapped
```

See [Output and variables](output.md) for all formats, separators, headers,
node formatting and shell integration.

## Exit codes and diagnostics

- `0` — the command completed successfully.
- `1` — an execution/runtime error occurred (invalid query, failed request,
  unreadable file, etc.).
- `2` — command-line arguments could not be parsed.

Warnings (for example, a link that could not be followed) go to stderr and do
not stop the run. `--silent` / `-s` / `-q` suppresses warnings; `--verbose`
enables extra diagnostics. Use `--print-received-headers` to print HTTP
response headers to stderr.

If a follow target fails, the page is skipped and the remaining pipeline
continues. If an input cannot be loaded or an extraction fails, the run ends
with exit code `1`. The output is rendered after execution completes, so an
execution error normally produces no partial stdout.

## Shell quoting

Quoting matters because `$` starts XPath/XQuery variables and `>`/`<` can be
shell redirection:

```sh
# Bash/POSIX shells and PowerShell: single quotes protect XPath variables
rxidel data.json -e '$json("items")()("name")'

# Windows cmd.exe: double quotes protect &, |, < and >; $ is literal in cmd
rxidel data.json -e "$json('items')()('name')"
```

On Windows `cmd.exe`, `&`, `|`, `<`, `>` and `^` have special meaning. Prefer
double quotes around expressions there. For shell-specific export workflows,
see [Output and variables](output.md#shell-export-bash-and-cmd).

## Examples

The upstream homepage contains a large collection of examples. These are
working equivalents for this implementation:

### Follow links and extract titles

```sh
rxidel https://example.org -f //a -e //title
rxidel https://example.org -f "css('a')" --css title
rxidel https://example.org -f '<a>{.}</a>*' -e '<title>{.}</title>'
```

### Pattern extraction

```sh
rxidel example.xml -e '<x><foo>ood</foo><bar>{.}</bar></x>'
```

Markers inside attribute values are evaluated with the surrounding matched
element as context. Use `@attr` explicitly to read the attribute; for example:

```sh
rxidel page.html -e '<a class="item" href="{url:=@href}">{title:=.}</a>+'
```

### JSON access

```sh
rxidel file.json -e '$json(10)'
rxidel file.json -e '$json()'
rxidel file.json -e '$json("foo")("bar")'
rxidel file.json -e '($json).foo.bar'
rxidel file.json -e '$json/foo/bar'
rxidel file.json -e '$json?foo?bar'      # XPath 3.1 lookup syntax
rxidel file.json -e '$json("abc")()().xyz/(u,v)'
```

### Table rows to CSV-like lines

```sh
rxidel page.html -e '//tr / string-join(td, ",")'
```

### XQuery table construction

```sh
rxidel --xquery '<table>{for $i in 1 to 10 return <tr><td>{$i}</td><td>{if ($i mod 2 = 0) then "even" else "odd"}</td></tr>}</table>' --output-format xml
```

### Export shell variables

```sh
eval "$(rxidel page.html -e 'title:=//title' -e 'links:=//a/@href' --output-format bash)"
```

The shell output format and its multiple-value rules are covered in
[Output and variables](output.md#shell-export-bash-and-cmd).

Continue to [Querying and extraction](querying.md).
