# Function reference

[Documentation index](../README.md) · [User guide](README.md) · [Previous: Multipage templates](multipage.md) · [Next: CLI reference](reference.md)

This page lists the function families implemented by `rxidel`. Function
names and signatures generally follow XPath/XQuery and the Xidel extension
library. The upstream
[Internet Tools/Xidel function list](https://www.benibela.de/documentation/internettools/xpath-functions.html)
is the most complete reference for the original engine; this page documents
the surface actually available in the Rust implementation.

Standard functions can be called without the `fn:` prefix. Recognized prefixes
include `xs:`, `math:`, `map:`, `array:`, `jn:`, `libjn:`, `jsoniq:`, `file:`
and `x:`. Some extension functions also work without a prefix.

## Quick examples

```sh
# Extract regex matches
rxidel -e 'extract("abc123def456", "[0-9]+")'

# Join non-string values
rxidel -e 'join((1, 2, 3), "-")'

# Convert bases
rxidel -e 'x:integer("0x20"), x:integer-to-base(255, 16)'

# Select nodes with CSS inside XPath
rxidel page.html -e "css('a.item')/@href"

# Read or write files
rxidel --xquery "file:read-text('notes.txt')"
```

```text
123
456
```

For stateful Xidel helpers, the `x:` prefix is recommended:

```sh
rxidel page.html -e 'a:=1' -e 'x:get("a", 0)'
rxidel page.html -e 'x:request({"url": "data.json"})'
```

## Core XPath/XQuery functions

### Context, booleans and basic sequences

`position()`, `last()`, `count()`, `empty()`, `exists()`, `boolean()`,
`not()`, `true()`, `false()`

Sequence functions:

`head()`, `tail()`, `reverse()`, `subsequence()`, `distinct-values()`,
`index-of()`, `insert-before()`, `remove()`, `deep-equal()`, `zero-or-one()`,
`one-or-more()`, `exactly-one()`, `unordered()`, `sort()`, `for-each()`,
`filter()`, `fold-left()`, `fold-right()`, `for-each-pair()`

### Strings and regular expressions

`string()`, `data()`, `number()`, `string-length()`, `normalize-space()`,
`upper-case()`, `lower-case()`, `concat()`, `string-join()`, `join()`,
`substring()`, `string-to-codepoints()`, `codepoints-to-string()`,
`translate()`, `contains()`, `starts-with()`, `ends-with()`,
`substring-before()`, `substring-after()`, `matches()`, `replace()`,
`tokenize()`, `compare()`, `codepoint-equal()`, `encode-for-uri()`,
`iri-to-uri()`, `escape-html-uri()`, `format-number()`, `format-integer()`

`join(sequence[, separator])` is the Xidel convenience function: it is similar
to `string-join`, but accepts arbitrary values and uses a single space as the
default separator. `join((1,2,3))` returns `"1 2 3"`.

`format-number()` supports common picture patterns. `format-integer()` supports
decimal pictures with grouping and zero padding, Roman numerals, alphabetic
sequences, English number words and the `;o` ordinal modifier.

`contains()`, `starts-with()` and `ends-with()` accept an optional collation
URI. The codepoint collation and
`http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive`
are supported. UCA URIs with `strength=primary` use Unicode case folding and
accent stripping; `strength=secondary` uses case folding without stripping
accents. `alternate=blanked` ignores hyphens. `numeric=yes` raises `FOCH0004`
instead of silently applying the wrong ordering; full locale tailoring and
UCA numeric/fallback semantics beyond these modes are not implemented. Other
collation URIs raise `FOCH0002`.

### Numbers and math

`abs()`, `ceiling()`, `floor()`, `round()`, `round-half-to-even()`, `sum()`,
`avg()`, `min()`, `max()`, `int()`

The unprefixed `int()` is an Xidel-style integer conversion (similar to
`xs:integer`); invalid input raises `FORG0001`.

`random-number-generator([$seed])` returns a map with `number`, `next` and
`permute`. Follow-up maps carry a fresh encoded state; the original map and its
functions remain unchanged. Equal seeds produce the same initial number,
`next()` sequence and permutation.

Math functions:

`math:abs()`, `math:acos()`, `math:asin()`, `math:atan()`, `math:atan2()`,
`math:ceiling()`, `math:cos()`, `math:e()`, `math:exp()`,
`math:exp10()`, `math:floor()`, `math:log()`, `math:log10()`, `math:pi()`,
`math:pow()`, `math:round()`, `math:round-half-to-even()`, `math:sin()`,
`math:sqrt()`, `math:tan()`

### Nodes and documents

`name()`, `local-name()`, `namespace-uri()`, `node-name()`, `resolve-QName()`,
`root()`, `has-children()`, `base-uri()`, `static-base-uri()`, `document-uri()`, `nilled()`,
`generate-id()`, `path()`, `lang()`, `id()`

Document, parsing and serialization functions:

`serialize()`, `parse-xml()`, `parse-xml-fragment()`, `parse-html()`,
`parse-json()`, `json()`, `json-doc()`, `serialize-json()`, `doc()`,
`doc-available()`, `unparsed-text()`, `unparsed-text-lines()`,
`unparsed-text-available()`, `resolve-uri()`, `trace()`, `error()`,
`environment-variable()`

Construction and function-item helpers:

`object()`, `array()`, `apply()`, `function-arity()`, `function-name()`,
`function-lookup()`

Notes:

- `parse-json()` uses the unified JSON representation and `json()` follows the
  selected JSON mode; see [JSON and JSONiq](querying.md#json-and-jsoniq).
- `root()` on a node constructed by an element constructor returns the
  top-level constructed element, matching the Xidel behavior expected by JSON
  object/array tests rather than the strict XDM document-node result.
- `id()` and `lang()` have simplified matching behavior.
- `nilled()` returns the empty sequence.

### Higher-order functions

Inline functions, named function references (`name#arity`) and closures are
supported:

```xquery
let $double := function($x) { $x * 2 }
return (for-each(1 to 3, $double), $double(21))
```

Available higher-order built-ins include `apply()`, `filter()`, `for-each()`,
`for-each-pair()`, `fold-left()`, `fold-right()`, `sort()`, `map:for-each()`
and `array:for-each()`.

### Date/time (partial)

The following functions implement the commonly used date/time subset. The
full W3C type model is still not complete:

`current-date()`, `current-dateTime()`, `current-time()`,
`implicit-timezone()`, `dateTime()`, `string-to-dateTime()`,
`format-dateTime()`, `format-date()`, `format-time()`,
`adjust-dateTime-to-timezone()`,
`year-from-date()`, `year-from-dateTime()`, `month-from-date()`,
`month-from-dateTime()`, `day-from-date()`, `day-from-dateTime()`,
`hours-from-dateTime()`, `hours-from-time()`, `minutes-from-dateTime()`,
`minutes-from-time()`, `seconds-from-dateTime()`, `seconds-from-time()`

`xs:date(...) + xs:yearMonthDuration(...)` is implemented, including end-of-month
clamping. Date subtraction and date/dateTime plus `xs:dayTimeDuration(...)`
produce the corresponding XPath value or duration. `years-from-duration()`,
`months-from-duration()`, `days-from-duration()`, `hours-from-duration()`,
`minutes-from-duration()` and `seconds-from-duration()` are available.
Date/time pictures include numeric widths, month and weekday names, English
ordinals, AM/PM, fractional seconds and `[Z]`/`[z]` timezone output. Locale
selection, every named picture component and the complete mixed
`xs:duration`/timezone model are not yet complete.

### Type constructors

`xs:string()`, `xs:boolean()`, `xs:decimal()`, `xs:double()`,
`xs:float()`, `xs:int()`, `xs:integer()`, `xs:long()`, `xs:short()`,
`xs:byte()`, `xs:unsignedInt()`, `xs:nonNegativeInteger()`,
`xs:positiveInteger()`, `xs:normalizedString()`, `xs:token()`,
`xs:anyURI()`, `xs:untypedAtomic()`, `xs:base64Binary()`, `xs:QName()`

These constructors convert values for evaluation. Explicit `xs:int`,
`xs:float` and `xs:untypedAtomic` values also retain their constructor
annotation for `--print-type-annotations`; full schema type metadata and static
typing remain partial.

Decimal literals use arbitrary-precision `xs:decimal` arithmetic without
changing their unannotated output form. Addition, subtraction, multiplication,
comparison, unary minus, `idiv`, `mod` and integer/decimal division are exact;
non-terminating division is rounded to 18 fractional digits as in Xidel.

## JSON, array and map functions

### JSONiq / jn functions

`jn:null()`, `jn:is-null()`, `jn:keys()`, `jn:members()`, `jn:values()`,
`jn:size()`, `jn:type()`, `jn:parse-json()`, `jn:json-doc()`, `jn:serialize()`,
`jn:encode-for-uri()`

`libjn:` and `jsoniq:` are accepted aliases for the JSONiq prefix. The
unprefixed forms `json()`, `parse-json()`, `json-doc()`, `serialize-json()`
and `object()`/`array()` are also available. `jn:keys` on an array returns
1-based integer positions; on an object it returns property names.
`jn:members` / `jn:values` flatten object property values or array members.

`json-to-xml()` and `xml-to-json()` implement the standard XML representation
of JSON in the `http://www.w3.org/2005/xpath-functions` namespace for maps,
arrays, strings, numbers, booleans and null. `collation-key()` returns a
base64 binary key for the UTF-8 code units; collation-specific key semantics
and locale collations are not yet available.

### Map functions

`map:get()`, `map:contains()`, `map:keys()`, `map:size()`, `map:put()`,
`map:remove()`, `map:entry()`, `map:merge()`, `map:find()`, `map:for-each()`

`map:merge()` accepts a second options object with a `duplicates` property:
`use-first` (default), `use-last`, `combine` or `reject`.

### Array functions

`array:size()`, `array:get()`, `array:put()`, `array:append()`, `array:join()`,
`array:subarray()`, `array:remove()`, `array:insert-before()`, `array:head()`,
`array:tail()`, `array:reverse()`, `array:flatten()`, `array:for-each()`,
`array:for-each-pair()`, `array:filter()`, `array:fold-left()`,
`array:fold-right()`, `array:sort()`

Array positions are 1-based. `map:find()` returns an array of matching values
found recursively in maps and arrays; `array:for-each-pair()` returns an array
of the per-position callback results.

## File module

The EXPath-style `file:` family currently includes:

- text: `file:read-text()`, `file:read-text-lines()`, `file:write-text()`,
  `file:append-text()`, `file:write-text-lines()`, `file:append-text-lines()`
- binary/base64: `file:read-binary()`, `file:write-binary()`,
  `file:append-binary()`, `file:base64Binary()`, `file:base64-encode()`,
  `file:base64-decode()`
- files and directories: `file:exists()`, `file:is-dir()`, `file:is-file()`,
  `file:size()`, `file:last-modified()`, `file:name()`, `file:parent()`,
  `file:create-dir()`, `file:delete()`, `file:copy()`, `file:move()`,
  `file:list()`, `file:children()`, `file:create-temp-file()`,
  `file:create-temp-dir()`
- paths and environment: `file:resolve-path()`, `file:path-to-uri()`,
  `file:path-to-native()`, `file:dir-separator()`, `file:path-separator()`,
  `file:line-separator()`, `file:temp-dir()`, `file:current-dir()`,
  `file:base-dir()`
- writing sequence values: `file:write()`, `file:append()`

The upstream file-module test suite runs in the default compatibility harness
against a temporary workspace with portable path substitutions. All 35 upstream
cases now match exactly, including raw-byte text output, `file:append`
formatting, date/time subtraction, binary write offsets and Windows
file-URI/native-path formatting. Behavior outside that suite is not separately
validated.

## Xidel / rxidel extension functions

| Function | Purpose |
| --- | --- |
| `extract(input, pattern[, match[, flags]])` | Apply a regex and return matches; `match` selects capture-group numbers |
| `join(sequence[, separator])` | Join values with a separator (default space) |
| `css(selector[, node])` | Select nodes with CSS below the context node or an optional node |
| `eval(expression)` | Evaluate an XPath/XQuery expression string |
| `inner-html([node])`, `outer-html([node])` | HTML content/serialization |
| `inner-xml([node])`, `outer-xml([node])` | XML content/serialization |
| `form(form-node[, overrides])` | Build a request object from an HTML form |
| `request-combine(request, overrides)` | Modify a request object |
| `match(template, node)` | Pattern-match a template against a node |
| `transform(value, function)` | Recursively transform nodes with a callback |
| `x:request(request)` | Perform an HTTP/file request from an expression |
| `x:get(name[, default])` | Read a local/global variable or default |
| `x:get-log([name])` | Read the assignment history |
| `x:clear-log([name])` | Clear assignment-log entries |
| `x:argc()`, `x:argv(index)` | Raw command-line arguments (0-based index) |
| `x:integer(value[, base])`, `x:integer-to-base(value, base)` | Base-prefix-aware integer conversion |
| `x:call-action(name)`, `x:has-action(name)` | Invoke/check multipage template actions |
| `read()` | Read a line from stdin |
| `system(command)` | Run a shell command and return its stdout |
| `stop()` | Raise a control error |
| `garbage-collect()` | No-op compatibility helper |

Examples:

```xquery
extract("ver=1.2.3", "ver=([0-9.]+)", 1)
form((//form)[1], {"user": "alice"})
outer-xml(//article[1])
x:call-action("details")
```

### Notes and caveats

- `form()` accepts a form node (or a document containing a form) and returns a
  request object with `url`, `method` and `post`. Multipart enctypes are sent
  as `multipart/form-data`; the override argument can be an object, array of
  objects or URL-encoded string.
- `x:request()` returns an object containing URL, headers, raw body and, when
  applicable, parsed `json`/`doc`, content `type` and HTTP `status`.
- `x:get-log()` returns assignment records; `x:clear-log()` removes both the
  recorded entries and the current variable values, like Xidel 0.9.8.
- `read()` consumes buffered piped stdin line by line; with an interactive
  terminal it reads the next line from the terminal. Stdin used to supply the
  query or a request option is not also exposed to `read()`.
- `system()` runs through `cmd /C` on Windows and `sh -c` elsewhere. Never pass
  untrusted strings to it.
- `transform()`/`x:transform()` handle element and document trees recursively;
  `always-recurse: true()` also transforms nodes returned by the callback.
  `x:replace-nodes()` replaces selected nodes, including inside document
  nodes; replacing attributes or namespace nodes is not specially handled.
- `fn:transform()` is the W3C XSLT entry point and accepts the core
  `stylesheet-text`, `stylesheet-location`, `stylesheet-node`, `source-node`,
  `source-file` and `initial-template` options. It returns a map with `output`
  and an empty `messages` sequence. It is separate from Xidel's callback-based
  `transform`/`x:transform`.
- `matched-text()` and `x:matched-text()` return the text consumed by the current
  pattern span from the marker position up to the next line break, including
  text nodes from intervening elements. A `<br>` matched by the following
  pattern unit or a literal newline terminates the span. The function is
  meaningful inside pattern markers; ordinary XPath calls remain unknown
  functions.

## Functions intentionally not provided

The following categories exist in the upstream function list but are not
complete here: full XML Schema/type functions, full duration/timezone
arithmetic, and locale/collation-specific sorting. See the
[compatibility guide](../project/compatibility.md) for what this means for
upstream test coverage.

`collection($uri)` and `uri-collection($uri)` use a local filesystem model:
the URI may name a single XML/XHTML/HTML file or a directory of such files.
`collection()` returns parsed document nodes in sorted filename order;
`uri-collection()` returns the corresponding `file:` URIs. There is no default
collection and HTTP collection URIs are not implemented.

`load-xquery-module($uri, $options?)` loads an XQuery library module from
`location-hints` or the configured module paths. It returns a map with
`functions` and `variables`. Functions are grouped by their declared
`prefix:local` name and arity string and are callable function items. Because
rxidel's map keys are strings, these keys are not typed `xs:QName` values as in
the strict W3C signature; modules using a declared namespace prefix are
supported.

## Optional XSD and XSLT modules

`x:validate-xsd($node, $schema)` validates the serialized node against an XSD
schema supplied inline or as a filesystem path. It returns `true()` when the
instance has no schema-validation errors and `false()` otherwise. Schema
compilation or XML parsing errors raise an XPath error. Validation uses
`xsd-schema` 0.4 with its default XSD 1.0 feature set. On success, resolved
schema types are attached to the nodes of that in-memory document for the
built-in schema-aware string handling: element-only ignorable whitespace is
excluded from the typed string value, complex/QName element arguments are
rejected where a string is required, and non-string atomic arguments are
rejected when a schema context is active. This is a focused schema-aware layer
for string typing, not a complete PSVI or schema-aware XQuery implementation;
XSD 1.1 and general typed atomization/comparison are not exposed.

`x:xslt($source-node, $stylesheet)` runs an XSLT transformation using
`weft-xpath-ir` 0.3 and returns a document node for XML output or a string for
non-XML output. The stylesheet may be a string literal or a node. This is an
optional interoperability module: the library documents broad XPath/XQuery
coverage and incomplete XSLT 3.0 conformance, so arbitrary stylesheets and
every optional feature are not guaranteed. `fn:transform()` remains separate
from this Xidel-style helper.

[Back to documentation index](../README.md)
