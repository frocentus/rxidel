# FAQ and caveats

[Documentation index](../README.md) · [User guide](README.md) · [Previous: CLI reference](reference.md)

This page answers questions that regularly come up when writing XPath,
XQuery, JSON and pattern queries, and lists pitfalls specific to this
implementation. It is based on the upstream Xidel
[FAQ](https://github.com/benibela/xidel/wiki/Frequently-asked-questions) and
[Caveats](https://github.com/benibela/xidel/wiki/Caveats) pages, adapted where
the Rust implementation differs.

## Extracting values

### How do I get the last matching node?

Predicates apply to each parent's child set. Parenthesize the whole sequence
first:

```sh
# Last bar inside each foo (not what is usually wanted)
rxidel page.html -e '//foo/bar[last()]'

# Last bar overall
rxidel page.html -e '(//foo/bar)[last()]'
```

### How do I get the title attribute of links whose href contains text?

Put the condition on the link element:

```sh
rxidel page.html -e '//a[@href[contains(., "contentFile.aspx")]]/@title'
rxidel page.html -e '//a[contains(@href, "contentFile.aspx")]/@title'
```

Alternatively, navigate from the attribute back to its element:

```sh
rxidel page.html -e '//a/@href[contains(., "contentFile.aspx")]/../@title'
```

### How do I find elements containing some text?

`contains(., ...)` also matches ancestors, because an ancestor's string value
includes descendant text:

```sh
rxidel page.html -e '//*[contains(., "searched text")]'
```

To restrict the match to direct text children:

```sh
rxidel page.html -e '//*[text()[contains(., "searched text")]]'
```

Use `matches(...)` instead of `contains(...)` for regular expressions.

### How do I provide a default value when a result is empty?

```sh
rxidel page.html -e '(//title, "untitled")[1]'
```

If `//title` exists, the first item is the title; otherwise the first item is
the fallback string. For an empty sequence, an alternative is an `if` or
`exists()` expression.

### Why does `//table/tr` return nothing in HTML?

HTML5 parsing creates an implicit `<tbody>` between `<table>` and `<tr>`.
Use `//table//tr` or `//table/tbody/tr`. The same applies to other optional
HTML structure such as missing `body` elements.

### How do I read JSON?

```sh
rxidel data.json -e '$json'
rxidel data.json -e '$json(10)'          # 10th array member
rxidel data.json -e '$json()'            # all array members
rxidel data.json -e '$json("foo")("bar")'
rxidel data.json -e '($json).foo.bar'
rxidel data.json -e '$json/foo/bar'
rxidel data.json -e '$json?foo?bar'      # JSON 3.1 lookup style
```

Property access is sequence-transparent, so the same selector can be applied
to a single value or a sequence of values. Arrays become sequences with `()`.
See [JSON and JSONiq](querying.md#json-and-jsoniq) for mode and null rules.

### Why does my pattern fail?

- A non-void element in a pattern must have its closing tag. `<a href="...">`
  without `</a>` is a parse error; write `<a href="..."></a>` or, for a
  self-contained match, close the element explicitly.
- Attribute matching is literal except for `class`, which uses
  whitespace-separated, case-insensitive token matching. Use markers, CSS or
  XPath when you need more flexible attribute semantics.
- A marker inside an attribute value is evaluated with the matched attribute
  as context: `href="{$link}"` and `href="{link:=.}"` capture the attribute
  value. The older `href="{link:=@href}"` form still works as a fallback.
- A missing mandatory segment makes the whole pattern fail. Use `?`, `*`,
  `t:optional` or `t:condition` for optional pieces. A top-level mismatch is
  reported as a `pattern matching failed` error.
- The pattern engine supports a subset of upstream commands; see
  [Pattern templates](querying.md#pattern-templates) and
  [pattern matching details](../project/compatibility.md#pattern-matching-details).

## Inputs, stdin and shell quoting

### How do I process output from another program?

Give `rxidel` explicit stdin:

```sh
grep pattern page.html | rxidel - -e //title
```

When stdin is piped and no input was named, this implementation also uses it
as an implicit input:

```sh
cat data.json | rxidel -e '($json).items'
```

`-e -`, `--extract-file -`, `--follow-file -` and `--template-file -` read the
expression/template itself from stdin instead. If stdin is used for one of
those expressions, it is not also used as an implicit input.

### Why does my XPath variable disappear in Bash/PowerShell?

The shell expanded `$json` before `rxidel` saw it. Quote the expression with
single quotes in Bash/POSIX shells and PowerShell:

```sh
rxidel data.json -e '$json("items")'
```

In `cmd.exe`, `$` is literal but `&`, `|`, `<`, `>` and `^` are special; use
double quotes around expressions.

### How do I pass a value into a query?

```sh
rxidel page.html --variable page=2 -e '$page'
rxidel page.html --variable HOME -e '$HOME'       # from the environment
```

`--variable` values are strings unless the query converts them.

### Why is my XML/HTML structure different from what I expected?

- The HTML5 parser inserts missing `html`, `head`, `body`, `tbody`, etc.
- `auto` chooses HTML for known HTML root elements such as `<a>`, `<div>` or
  `<html>`; use `--input-format xml` or `xml-strict` for XML documents.
- Inline HTML/XML is recognized when it starts with `<`; otherwise it may be
  interpreted as a literal string or a path.
- HTML tag/attribute names are case-insensitive; XML is case-sensitive.
- `xml-strict` rejects malformed XML, whereas `xml` makes a tolerant parse.

## Following and HTTP

### Why does `-f` produce no output?

Check these points:

- A follow expression must select links/targets from the current page.
- Without a later extraction, following alone does not print the followed
  pages. Add `-e //title` or another extraction after the follow.
- Relative URLs are resolved against the current page URL; inspect with
  `-e '($url, //a/@href)'`.
- Failed follow targets produce warnings, not hard failures. Remove
  `--silent` to see the reason.
- HTML tables/links may need `//` rather than a direct child step because of
  implicit HTML structure.
- `--follow-level 0` disables following entirely.

### How do I follow links selected by CSS?

```sh
rxidel page.html -f "css('a.next')" -e //title
# also valid: --follow-kind=css -f "a.next"
```

### Why do HTTPS requests fail?

- Use `--no-check-certificate` only if a site's certificate is invalid and you
  accept the risk.
- The HTTP implementation uses the platform TLS library (native-tls); a proxy
  or corporate interception may require a trusted certificate.
- `--ca-certificate`/`--ca-directory` are accepted for compatibility but are
  currently ignored.
- Set `--user-agent` if a server rejects the default agent.
- Use `--load-cookies`/`--save-cookies` for session cookies; the in-memory
  cookie jar is shared across requests, and cookie files use curl's Netscape
  HTTP Cookie File format (including `#HttpOnly_` lines).

### How do I handle an expected 404 or another HTTP error?

Use `--error-handling`:

```sh
rxidel --error-handling "404=accept" page.html -e //title
```

The accepted rule forms are status, `4xx`, `4*`, `*` and `xxx`. Without a
matching rule, an HTTP status of 400 or above is an error. In multipage
templates, `<try>`/`<catch>` can catch it as an HTTP error such as
`http:404`.

### How do I submit a form?

```sh
rxidel page.html -f "form((//form)[1], {'user': 'alice', 'password': 'secret'})" -e //title
```

Or capture a form and send explicit fields with `-F`:

```sh
rxidel -F "user=alice" -F "password=secret" https://example.com/login
```

The `form()` helper collects text inputs, textareas and selects; it skips
disabled controls and unchecked boxes. The form's `action` and `method` are
used. Multipart file uploads are best done with command-line `-F`.

### How do I debug which pages were visited?

Use `--print-received-headers` (headers to stderr) or inspect `$url` while
following:

```sh
rxidel start.html -f //a -e '($url, //title)'
```

`--allow-repetitions` disables duplicate-page suppression; this can make
loops visible.

## Output and variables

### Why are my expressions printed with `name := ...`?

In the adhoc format, assignments are displayed with their variable name. This
includes pattern markers such as `{title:=.}`. Use `--hide-variable-names` to
print only values, or use a wrapped format when a program consumes output.

### What is the default variable name?

- For non-multipage patterns/expressions, the unnamed-result label is `result`
  and can be changed with `--default-variable-name`.
- Multipage pattern matches are labelled `_result`.
- Global variables created with `:=` keep the name used in the expression.

`_follow` is excluded from output by default because it controls following.
Use `--extract-exclude`/`--extract-include` to filter assignment names.

### Why are XML tags missing from my output?

By default, a node is printed using its string value. If you want markup,
select `--output-node-format=xml` or `--output-format xml` (the raw XML format
implies native node serialization unless overridden).

### How do I get machine-readable output?

Use `--output-format json-wrapped` or `xml-wrapped`. These formats preserve
record boundaries, variable names, sequences, objects and repeated
assignments. `--output-format json-wrapped` for duplicate assignments produces
arrays:

```sh
rxidel -e '(a:=1,b:=2,a:=3,c:=4)' --output-format json-wrapped
```

See [Output and variables](output.md#machine-readable-wrapped-output).

### How complete is `--print-type-annotations`?

Strings are shown in quoted form, and explicit `xs:int`, `xs:float` and
`xs:untypedAtomic` constructors retain their constructor annotation, for
example `xs:int("17")`. Full schema type metadata and annotations beyond the
measured constructor types remain partial.

## Language and semantics caveats

### `/` can reorder and deduplicate nodes

XPath path evaluation on node sequences has document-order/deduplication
semantics. If you want expression-order mapping, use the simple map operator
`!`:

```sh
# May reorder/deduplicate nodes
rxidel page.html -e '(//a, //a)/@href'

# Preserves the evaluation order of the left side
rxidel page.html -e '(//a, //a) ! @href'
```

This is standard XPath behavior and is also documented in the upstream
[caveats](https://github.com/benibela/xidel/wiki/Caveats).

### How does `group by` work?

`group by` partitions the current FLWOR tuple stream. Grouping variables are
bound to the key; variables not listed in the grouping specification become
sequences of their values across the group. For example:

```xquery
for $x in (1,2,3,4)
let $m := $x mod 2
group by $m
order by $m
return concat($m, ":", string-join($x ! string(.), ","))
```

This returns `0:2,4` followed by `1:1,3`. The grouping key expression after
`:=` is optional when grouping by an existing variable.

### How do I update a JSON file in place?

Use `--in-place` with a query that returns the new document, for example
`map:put($json, "name", "new")`, or the assignment extension
`($json).name := "new"`:

```sh
rxidel data.json --in-place -e 'map:put($json, "name", "new")'
```

The output is written back to the local input file instead of stdout. URL
inputs are rejected. See [In-place output](output.md#in-place-output) for the
grouping and empty-output details.

### Does `try { ... } catch ...` work in expressions?

Yes. Expression `try`/`catch` catches XPath evaluation errors; `catch *` and
named error tests (for example `catch err:FOAR0001`) are supported, as are the
standard error variables such as `$err:code` and their `Q{...}` form.
Multipage templates additionally support `<try>`/`<catch>`; see
[Multipage templates](multipage.md#try-catch).

### Why does a temporary assignment behave unexpectedly?

`$name := value` is a global assignment extension, even when used inside a
larger expression. It is not a local `let` binding. Prefer `let $x := ...` for
local temporaries, and avoid relying on assignment order inside `order by`
keys or other expressions that may be evaluated in a different order.

### Why does a dynamic index select the wrong item?

In XPath, `$seq[expr]` is a filter expression, not a random-access operator.
If `expr` is non-deterministic or changes per context, it applies to each item
in sequence. Bind the index first:

```xquery
let $i := 2
return $seq[$i]
```

### Why is `true`/`false`/`null` rejected in standard JSON mode?

In `--json-mode standard`, bare JSON literals are disabled by default. Use
the function forms `true()`, `false()` and `jn:null()`, or opt back into JSON
literals explicitly with `--no-json-literals=false`.

### Why do JSON null tests produce different counts in different modes?

JSON nulls are represented differently by design: in `unified`/`standard`
they are empty sequences, while in `jsoniq`/`deprecated` they are null items.
`parse-json` and `jn:parse-json` also differ in null representation. See
[JSON modes](reference.md#json-modes).

### Why are date/time operations on `xs:dateTime` incomplete?

Date/time support is partial. Current-date/time functions and simple
year/month/day extraction exist, but durations, timezone adjustments, date
formatting and full XSD date/time arithmetic are not implemented. Prefer
plain string processing for date manipulation in queries.

## Getting help

- [Project architecture](../project/architecture.md) explains the execution
  model if a pipeline behaves unexpectedly.
- [Compatibility](../project/compatibility.md) lists measured upstream gaps.
- The official Xidel pages remain useful for language examples:
  [homepage](https://www.videlibri.de/xidel.html),
  [readme](https://www.videlibri.de/xidel_readme.txt),
  [function list](https://www.benibela.de/documentation/internettools/xpath-functions.html),
  [pattern reference](https://www.benibela.de/documentation/internettools/extendedhtmlparser.THtmlTemplateParser.html).

[Back to documentation index](../README.md)
