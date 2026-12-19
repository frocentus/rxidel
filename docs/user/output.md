# Output and variables

[Documentation index](../README.md) · [User guide](README.md) · [Previous: Following and HTTP](following.md) · [Next: Multipage templates](multipage.md)

`rxidel` records every extraction result as an event (a named assignment or
an unnamed value). The renderer turns those events into one of several output
formats. This page describes the formats and the options that affect variable
names, node serialization and separators.

## Choosing an output format

| `--output-format` value | Purpose |
| --- | --- |
| `adhoc` (default) | Human-readable text: values, `name := value` assignments, JSON values |
| `xml` | Serialize the result as an XML document |
| `html` | Serialize the result as HTML |
| `xml-wrapped` | Machine-readable XML preserving sequences, objects and variable names |
| `json-wrapped` | Machine-readable JSON preserving records, names and repeated values |
| `bash` | Shell assignments for `eval "$(rxidel ...)"` |
| `cmd` | Batch assignments for `FOR /F ... DO` on `cmd.exe` |

Format names are case-insensitive. Output options are global to the run.
For compatibility with Xidel, place output options before extraction options
when composing complex command lines.

## Adhoc output

The default format prints one line per output item. String values are printed
without quotes; numbers, booleans and `null` use their natural representation.
Named assignments are printed as `name := value`:

```sh
rxidel '<x><a>1</a></x>' -e 'title:=//a' -e 'links:=//a/text()'
```

```text
title := 1
links := 1
```

Named assignments with a sequence value print the first item on the assignment
line and any remaining items as following lines.

JSON objects and arrays are printed as JSON. Standalone values use the
Xidel-style pretty layout: object properties on separate lines, primitive
arrays inline. Values printed as part of an assignment use a compact layout:

```sh
rxidel '{"a":[1,2,3],"b":{"x":"y"}}' -e '$json'
```

```json
{
  "a": [1, 2, 3],
  "b": {
    "x": "y"
  }
}
```

`--printed-json-format` (aliases `--output-json-indent`) accepts `compact` and
`pretty`/`indent`. In this build the option is accepted for command-line
compatibility, but the adhoc layout is currently fixed as described above; the
parser does not yet switch the JSON pretty-printer between those modes.

### Pattern and template names

For a pattern or template:

- named markers are printed as `name := value`;
- unnamed markers are printed as plain values if the pattern has no named
  markers;
- if a pattern has both named and unnamed markers, unnamed values are labelled
  with `--default-variable-name` (default: `result`);
- multipage patterns label unnamed matches `_result`.

Examples:

```sh
# Named markers
rxidel page.html -e '<a href="{url:=@href}">{title:=.}</a>+'

# Mixed markers: unnamed value gets the default label
rxidel page.html -e '<x><a>{heading:=.}</a><b>{.}</b></x>'

# Hide all labels
rxidel page.html -e '<a>{title:=.}</a>+' --hide-variable-names
```

Use `--default-variable-name NAME` to change the unnamed label. The option
affects adhoc/XML-wrapped/json-wrapped/shell output where the default name is
used.

`--extract-exclude names` and `--extract-include names` filter named output
events by comma-separated assignment name. The default extract exclusion list
contains `_follow`, which keeps follow-control variables out of normal output.
Unnamed values are not filtered. `--follow-exclude`/`--follow-include` are
accepted for compatibility but currently are not used to filter follow results
(other than the default `_follow` handling).

### Nodes and node formatting

By default, a node is rendered as its string value. To print markup, choose a
node format:

```sh
rxidel page.html -e //a --output-node-format xml
rxidel page.html -e //a --output-node-format html
```

| Value | Result |
| --- | --- |
| `text` | String value only (default for adhoc unless explicitly changed) |
| `xml` | XML serialization of the node |
| `html` | HTML serialization of the node |

`--printed-node-format` is an alias for `--output-node-format`. In raw `xml`
and `html` output, nodes default to the corresponding native format unless an
explicit node format is provided.

`--output-node-indent` pretty-prints element trees for XML/HTML node output.
The default width is two spaces per level; `--output-node-indent=4` selects four
spaces (issue #100). The numeric form uses `=`:

```sh
rxidel -e 'element nodes {(1 to 2) ! element node {attribute id {.}, "value" || .}}' \
  --output-node-format=xml --output-node-indent=4
```

```xml
<nodes>
    <node id="1">value1</node>
    <node id="2">value2</node>
</nodes>
```

The boolean form without a value keeps the default two-space indentation.
The width only affects XML/HTML node pretty-printing; JSON formatting is
controlled by the JSON output options.

### In-place output

`--in-place` rewrites local input files with their rendered output instead of
printing to stdout (issue #80):

```sh
rxidel data.json --in-place -e 'map:put($json, "name", "new")'
rxidel data.json --in-place -e '($json).name := "new"'
```

Records are grouped by the original input path and written back to that file.
Records without a file source (for example a pure `-e` expression) still go to
stdout. A URL input, or a page reached over HTTP, is rejected with an error when
`--in-place` is active. If a file produces no output record at all, it is left
untouched; a normal extraction record with no events rewrites the file to empty
output. In-place writes currently use UTF-8; `--output-encoding` is not applied
to them.

`--output-declaration TEXT` overrides the XML/HTML declaration. With adhoc node
serialization and explicit XML node format, the declaration is emitted before
the node, followed by a newline when indentation is enabled.

### Separators

`--output-separator TEXT` sets the separator between emitted items (default: a
newline). For adhoc output the separator is placed between output lines and a
final newline is written. A final line break is omitted only when the last
non-empty item is a node whose text already ends with a line break; string
results keep the final line break:

```sh
rxidel -e '(1,2,3)' --output-separator ';'
```

```text
1;2;3
```

The separator is also used between items in raw XML/HTML output.

## Raw XML and HTML output

`--output-format xml` emits an XML document with the default XML declaration
(`<?xml version="1.0" encoding="UTF-8"?>`) unless `--output-declaration` is
set. Named assignments become elements named after the variable; several
values become a wrapper element. For example:

```sh
rxidel '<x>123</x>' -e 'a:=1,b:=2' --output-format xml
```

```xml
<?xml version="1.0" encoding="UTF-8"?>
<xml>
<a>1</a>
<b>2</b>
</xml>
```

If a single native node is the only output and there are no assignments, it is
emitted directly without a synthetic wrapper. Named-assignment output follows
Xidel's per-extract rule: one assignment in an extract emits its element
directly, while several assignments in the same extract are wrapped in `<xml>`
(or `<html><body>` for HTML). Separate extracts that each yield one assignment
are emitted consecutively without a shared wrapper. For compatibility,
`--output-declaration`, `--output-header` and `--output-footer` replace the
declaration and the outer wrapper elements:

```sh
rxidel page.html -e //a --output-format xml \
  --output-header '<items>' --output-footer '</items>'
```

Selecting an attribute node directly with `--output-format xml` serializes the
attribute's text form (for example `rdf:about="..."`) inside the wrapper rather
than producing a standalone element or attribute. This mirrors the unresolved
upstream behavior in issue
[#62](https://github.com/benibela/xidel/issues/62); select an element (or use
text output) when you need a different representation.

The raw HTML format uses `<!DOCTYPE html>` by default. Named assignments become
`<span class="name">value</span>` elements and multiple values use an
`<html><body>` wrapper:

```sh
rxidel '<x>123</x>' -e 'a:=1,b:=2' --output-format html
```

```html
<!DOCTYPE html>
<html><body>
<span class="a">1</span>
<span class="b">2</span>
</body></html>
```

Use `--output-node-format` to control how a node itself is serialized inside
raw XML/HTML output. `--output-node-indent[=N]` pretty-prints nested elements
with N spaces per level (default 2; the HTML pretty-printer uses its own
block/inline layout).

## Machine-readable wrapped output

### XML-wrapped

`xml-wrapped` preserves sequences, objects, arrays, variable names and values.
Each record is represented as an `<e>` inside `<seq>`; objects use an
`<object>` element with child elements named after properties. Repeated
assignments to the same name appear as repeated elements.

```sh
rxidel -e '(a:=1,b:=2,a:=3,c:=4)' --output-format xml-wrapped
```

```xml
<?xml version="1.0" encoding="UTF-8"?>
<seq>
<e>
<object>
<a>1</a>
<a>3</a>
<b>2</b>
<c>4</c>
</object>
</e>
</seq>
```

This format is useful for machine consumption from XML-aware tools; for JSON
consumers use `json-wrapped` instead.

### JSON-wrapped

`json-wrapped` wraps all records in a JSON array. Named assignments become
object properties; if the same name is assigned multiple times, its values are
collected into an array. Plain expression values are represented as `result`
(or the configured default variable) or as sequence/array elements according
to the record shape.

```sh
rxidel -e '(a:=1,b:=2,a:=3,c:=4)' --output-format json-wrapped
```

```json
[
{
"a": [1, 3], 
"b": 2, 
"c": 4
}
]
```

Use it when the consumer is a JSON process (for example another pipeline stage):

```sh
rxidel page.html -e '<a>{.}</a>*' --output-format json-wrapped | jq .
```

## Shell export: bash and cmd

### bash

```sh
eval "$(rxidel page.html -e 'title:=//title' -e 'links:=//a/@href' --output-format bash)"
```

The bash format emits shell assignments for each output variable. A variable
with one value becomes a scalar; when the same variable receives multiple
values, the first is assigned to the scalar and indexed assignments
`name[0]`, `name[1]`, ... are emitted so that after `eval` the variable behaves
as a bash array:

```sh
rxidel '<html><title>T</title><a href="1"/><a href="2"/></html>' \
  -e 'title:=//title' -e 'links:=//a/@href' --output-format bash
```

```bash
title='T'
links='1'
links[0]="$links"
links[1]='2'
```

Values are single-quoted; single quotes are represented using the standard
shell close/double-quote/reopen sequence. Values containing newlines, carriage
returns or tabs use an ANSI-C `$'...'` string with escapes.

### cmd

```bat
FOR /F "delims=" %%A IN ('rxidel page.html -e "title:=//title" --output-format cmd') DO %%A
```

The cmd format emits `SET name=value` lines and uses `name[0]`, `name[1]`, ...
for multiple values, followed by `SET #name=count` when an array was created.
Characters meaningful to `cmd.exe` (`^ & | < > ;`) are escaped with `^`.

`--output-format bash` and `cmd` are primarily designed for assignment output.
Plain expression results use the default variable name; use named assignments
or `--default-variable-name` to control the shell variable name.

## Type annotations and hiding names

- `--print-type-annotations` switches string rendering to a quoted form and
  preserves explicit constructor annotations such as `xs:int("17")`,
  `xs:float("10")` and `xs:untypedAtomic("?")`. Metadata for other schema types
  remains partial.
- `--hide-variable-names` prints assignment values without `name := ` prefixes.
  For multiple values of one assignment, each value is printed on its own line.
- `--silent` / `--verbose` affect diagnostics, not the data output.
- `--output-encoding`, `--output-key-order` and `--color` are accepted for
  compatibility but currently do not change output (see the
  [CLI reference](reference.md#compatibility-only-options)).

## How records and empty results are emitted

- An extraction producing an empty sequence emits no adhoc line, but it still
  occupies a slot in bash/cmd variable arrays.
- A top-level pattern mismatch raises a `pattern matching failed` error and
  exits with status `1`. Multipage `<pattern>` elements still omit output for
  optional non-matches; see the
  [compatibility guide](../project/compatibility.md#pattern-matching-details).
- Multiple inputs and follows produce records in processing order. The
  `--output-header`/`--output-footer` options wrap the complete raw
  XML/HTML result, not each individual record.
- If execution fails, the run exits with status `1`; normal output is rendered
  only after the program completes successfully.
- Warnings from failed follow targets do not stop output; they go to stderr and
  are suppressed by `--silent`.

## See also

- [CLI and globals reference](reference.md#output-options)
- [Function reference](functions.md)
- [Compatibility guide](../project/compatibility.md)
- [Upstream readme: output formats](https://www.videlibri.de/xidel_readme.txt)

[Back to documentation index](../README.md)
