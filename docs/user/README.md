# rxidel user guide

This guide describes how to use `rxidel` to fetch, query and transform HTML,
XML, JSON and local data. It is written for the Rust implementation in this
repository. Where the behavior intentionally follows the original Xidel, the
guide points to the corresponding [upstream documentation](../project/upstream-sources.md).

`rxidel` installs two equivalent command names: `rxidel` and `xidel`. The
examples use `rxidel`; replace it with `xidel` if you prefer the upstream
name.

## Reading order

1. [Getting started](getting-started.md) — installation, inputs, a first query
   and the mental model behind the command line.
2. [Querying and extraction](querying.md) — XPath, XQuery, JSON access, CSS
   selectors, pattern templates and modules.
3. [Following, grouping and HTTP](following.md) — how extraction and following
   compose, how `[ ... ]` grouping works, forms/request objects, crawling and
   HTTP options.
4. [Output and variables](output.md) — adhoc output, XML/HTML/JSON-wrapped
   output, shell exports and variable naming.
5. [Multipage templates](multipage.md) — action files for multi-request
   workflows.
6. [Function reference](functions.md) — built-in functions supported by this
   implementation.
7. [CLI and globals reference](reference.md) — complete option/input-format
   reference and global variables.
8. [FAQ and caveats](faq.md) — common browser-scraping questions and pitfalls.

## The short version

A typical `rxidel` invocation is a left-to-right pipeline:

```sh
rxidel INPUT [ -e EXPR ] [ -e EXPR ] ... [ -f EXPR -e EXPR ] ...
```

- `INPUT` is a URL, a local file, `-` for stdin, or literal HTML/XML/JSON.
- `-e` / `--extract` evaluates an expression on the current page and emits its
  result.
- `-f` / `--follow` selects new pages and makes each one the current page for
  the operations that follow it.
- `[ ... ]` groups operations so a follow inside the group does not replace the
  page used after the group.
- Output options such as `--output-format` apply to the whole run.

Examples:

```sh
# XPath text extraction
rxidel https://example.org -e //title

# Follow every link and print the title of each linked page
rxidel page.html -f //a -e //title

# CSS selector
rxidel page.html --css 'div.content > a'

# Pattern/template extraction
rxidel page.html -e '<a class="item" href="{url:=@href}">{title:=.}</a>+'

# JSON input
rxidel data.json -e '$json("items")'
```

## Compatibility at a glance

This is a compatibility-focused Rust implementation, not a byte-for-byte port
of the Pascal program. Most common workflows work, and the repository contains
a converted copy of the upstream Xidel test suite with a measured baseline.
Known gaps and unsupported corners are documented in
[Compatibility](../project/compatibility.md).

If you need a feature that is not covered here, the upstream documentation is
still the best language reference:

- [XPath 3.1](https://www.w3.org/TR/xpath-31/)
- [XQuery 3.1](https://www.w3.org/TR/xquery-31/)
- [JSONiq specification](https://www.jsoniq.org/docs/JSONiqExtensionToXQuery/html-single/index.html)
- [Upstream Xidel function list](https://www.benibela.de/documentation/internettools/xpath-functions.html)
- [Upstream pattern matching reference](https://www.benibela.de/documentation/internettools/extendedhtmlparser.THtmlTemplateParser.html)

## Examples and tests

The examples and CLI contracts in this guide are exercised by
[`tests/docs_examples.rs`](../../tests/docs_examples.rs). The local HTTP,
form, cookie and download examples are covered by a loopback server in
[`tests/http_local.rs`](../../tests/http_local.rs), and
[`tests/docs_links.rs`](../../tests/docs_links.rs) checks the Markdown links in
the guides. Regression checks taken from the open issue tracker are in
[`tests/upstream_issues.rs`](../../tests/upstream_issues.rs).

Return to the [documentation index](../README.md).
