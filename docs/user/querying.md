# Querying and extraction

[Documentation index](../README.md) · [User guide](README.md) · [Previous: Getting started](getting-started.md) · [Next: Following and HTTP](following.md)

An extraction expression can be written in several languages. The choice is
usually detected automatically, but every call can also select an expression
kind explicitly.

## Choosing an expression kind

| Kind | Explicit options | Auto detection |
| --- | --- | --- |
| XPath | `--xpath EXPR`, `--extract-kind=xpath` | Default when the expression parses as a query |
| XQuery | `--xquery EXPR`, `--extract-kind=xquery` | Same parser as XPath, with constructors and prologs |
| CSS | `--css SELECTOR`, `--extract-kind=css` | Fallback when query parsing fails |
| Pattern | `--extract-kind=pattern` | Expressions whose first non-space character is `<` |
| Multipage | `--extract-kind=multipage`, `--template-file FILE` | Must be selected explicitly |

`--xpath`, `--xquery`, `--css` are shorthand for an extraction with that kind.
`--extract` / `-e` uses the currently selected `--extract-kind` (default
`auto`). `--extract-file FILE` reads an expression from a file;
`--follow-file FILE` reads a follow expression from a file. A value of `-` reads
the expression from stdin.

`--extract-kind` is a sticky/modifier option: it applies to subsequent
extractions, and if there are no subsequent extractions it applies to the
immediately preceding extraction. The same pattern applies to
`--follow-kind`, `--template-action`, `--extract-exclude`,
`--extract-include`, `--follow-exclude`, `--follow-include` and
`--follow-level`.

### Automatic detection details

For `auto`:

1. An expression whose first non-space character is `<` is parsed as a pattern.
   Use `--xquery` if you want to start an XQuery directly with an XML
   constructor such as `<result/>`.
2. Otherwise, the expression is parsed as XPath/XQuery (with legacy entity
   decoding; see below).
3. If query parsing fails, the expression is parsed as a CSS selector.
4. If neither parser accepts the expression, the query parse error is
   reported.

CSS selectors that are also valid XPath steps, such as `a`, are therefore
interpreted as XPath in `auto` mode. Use `--css` when the distinction matters.

### Many names for the same engine

Xidel added version-specific short options and aliases. This implementation
accepts many of them for compatibility:

- `--xpath`, `--xpath2`, `--xpath3`, `--xpath3.0`, `--xpath3.1` (and `3.0+` /
  `3.1+` in `--extract-kind`) use the shared query parser. The versioned
  aliases select the corresponding strict syntax mode (1.0, 3.0 or 3.1);
  `--xpath`/`--xquery` without a version keep Xidel extensions enabled.
- `--xquery`, `--xquery1`, `--xquery3`, `--xquery3.0`, `--xquery3.1` likewise.
- `--css` and `--extract-kind=css3` use the same CSS selector engine.
- `--extract-kind=pattern`, `patterns`, `template`, `templates`, `html`, `xml`
  and `html-pattern` all select pattern matching.

These modes control syntax extensions (see [Version and extension modes](#version-and-extension-modes));
full XPath 2/XQuery 1 semantic compatibility is still not claimed.

## XPath and XQuery

XPath and XQuery share the parser and evaluator. The practical difference is
how much of the language you use: XQuery adds prologs, function declarations,
FLWOR expressions and node constructors on top of the shared expression
syntax.

### Core syntax

Supported core features include:

- Paths with `/`, `//`, descendant and other axes, node tests (`*`, `text()`,
  `node()`, `comment()`, `processing-instruction()`, `element()`,
  `attribute()`), and predicates.
- Union (`|`), intersection and `except` on node sequences.
- Arithmetic, comparisons (`=`, `!=`, `<`, `<=`, `>`, `>=`, value comparisons),
  boolean operators, `||` string concatenation, `to` ranges, and the simple map
  operator `!`.
- Sequence construction, filtering (`[predicate]`), `if ... then ... else`,
  `switch`, `typeswitch`, quantified expressions (`some ... satisfies`,
  `every ...`), `try ... catch`, and inline functions / higher-order calls.
- FLWOR expressions with `for`, `let`, `where`, `group by`, `order by`,
  `count` and `return`.
- Maps and arrays, including `map { ... }`, `[ ... ]`, `array { ... }`, lookup
  (`?`), dynamic calls (`$array(1)`, `$object("key")`), and function items.
- Direct XML/HTML constructors, computed constructors (`element { ... }`,
  `attribute { ... }`, `text { ... }`, `comment { ... }`, `document { ... }`),
  and `x"..."` extended strings.
- Prolog declarations for namespace prefixes, the default element/function
  namespace, variables, functions, base URI, context item, boundary-space,
  ordering/construction/copy-namespace hints, options and module imports;
  XQuery `cast`, `castable` and `instance of` syntax is recognized, including
  sequence types such as `xs:integer+` and `element()`.

Examples:

```sh
# XPath
rxidel page.html --xpath '//a[@class="item"]/@href'

# XQuery with FLWOR
rxidel page.html --xquery 'for $a in //a order by $a/@href return concat($a/@href, " - ", $a)'

# XQuery constructors
rxidel page.html --xquery '<ul>{for $a in //a return <li>{string($a)}</li>}</ul>' --output-format xml

# Arithmetic and sequence operations
rxidel -e '(1 + 2 + 3) * 10, 1 to 3, reverse(1 to 3)'
```

### XQuery prologs and modules

A query can begin with declarations:

```xquery
declare namespace local = "urn:example";
declare variable $local:limit as xs:integer := 10;
declare function local:twice($x) { $x * 2 };

for $i in 1 to $local:limit
return local:twice($i)
```

Recognized declarations:

- `declare namespace PREFIX = "URI";`
- `declare default element namespace "URI";`
- `declare default function namespace "URI";`
- `declare default collation "URI";` (retained as static context)
- `declare variable $name [as TYPE] [external] [:= expression];`
- `declare function name(params) [as TYPE] { body };`
- `import module [namespace prefix =] "uri" [at "location", ...];`
- `declare base-uri "URI";`
- `declare context item [as TYPE] [:= expression | external];`
- `declare boundary-space preserve|strip;`
- `declare ordering ordered|unordered;`
- `declare construction preserve|strip;`
- `declare copy-namespaces preserve|no-preserve[, inherit|no-inherit];`
- `declare option QName "value";`
- `declare decimal-format ...;` (retained as static context)
- A leading `xquery version "...";` selects the strict syntax mode; see
  [Version and extension modes](#version-and-extension-modes).

Namespace declarations are used for name tests and constructed element names.
XML input namespaces are read from `xmlns`/`xmlns:PREFIX`, prefixed name tests
resolve the declared prefix to a namespace URI, and an unprefixed element name
uses the declared default element namespace. Unprefixed names without a default
element namespace retain Xidel's local-name matching behavior, which keeps
queries on HTML/XHTML and unbound XML usable without extra declarations.
Constructed prefixed/default-namespaced elements receive matching namespace
declarations in XML output.

`declare base-uri` supplies `static-base-uri()` and the default base for
`resolve-uri()`; `declare context item` provides an initial context item for
queries without external input; `declare boundary-space strip` removes
whitespace-only text nodes in direct element constructors. Ordering,
construction, copy-namespace, default-function-namespace, option and
decimal-format declarations are parsed and retained; their deeper schema/optimizer
semantics remain partial.

### Version and extension modes

A leading declaration such as `xquery version "3.1";` or `xquery version "1.0";`
switches to strict XQuery syntax: bare assignments, JSON object literals, bare
JSON literals, dot notation, extended strings and pattern bindings are disabled;
XQuery 1.0/3.0 also reject map/array constructors while 3.1 allows them.
The suffixes `-xidel` and `-jsoniq` re-enable the Xidel or JSONiq extension
families respectively. Existing JSON/CLI compatibility safeguards (for example
`--json-mode standard`) still apply.

The same syntax modes can be selected from the command line with versioned
aliases (`--xquery1`, `--xquery3.0`, `--xquery3.1`, `--xpath2`, …).
`--no-extended-strings`, `--dot-notation=on|off`, and `--no-json` provide
individual extension toggles. See the [CLI reference](reference.md) for the
exact flag list.

External variables can be supplied at the command line:

```sh
rxidel page.html --variable limit=10 --xquery '$limit'
rxidel page.html --xquery 'declare variable $HOME as xs:string external; $HOME'
```

`--variable NAME=VALUE` sets a CLI variable. `--variable NAME` reads the value
from the environment. Values can be comma-separated.

Modules can be loaded with:

```sh
rxidel --module lib=utils.xqm -e 'lib:answer()'
rxidel --module-path ./lib -e 'import module namespace u = "urn:utils" at "utils.xqm"; u:answer()'
```

Relative module and pattern locations are resolved against the directory of the
query/template file when there is one (`--extract-file`, a positional `.xq`
file, or `--template-file`), then against `--module-path`. An `import module`
without an `at` location uses a module that was already loaded with
`--module`; it does not search a module by namespace URI alone in this build.
A module's `declare function` and `declare variable` declarations become
available through the module prefix.

### Xidel extensions

The evaluator supports several Xidel-specific conveniences:

- **Bare and `$` assignments**: `title := .` and `$title := .` add a global
  variable. Assignments are visible in later expressions and in the assignment
  log. Named pattern markers use the same mechanism.
- **Property assignment**: `$json("a") := 12` and `$json?1?c := 10` update a
  copied object/array stored in a global variable. These updates are silent and
  return the updated value.
- **JSONiq/JSON constructors**: `[...]`, `{...}`, JSON literals (`true`,
  `false`, `null`) and global variable lookup syntax. Behavior differs by
  `--json-mode`; see [JSON and JSONiq](#json-and-jsoniq).
- **Dynamic array/object access**: `$json(10)` reads the tenth member,
  `$json()` flattens members to a sequence, `$json("key")` looks up a property,
  and `$json?key` or `$json/key` works as sequence-transparent access.
- **`_follow`**: assigning to `_follow` in an extraction makes its value
  available to the next follow expression. `_follow` is excluded from output by
  default; see [Following, grouping and HTTP](following.md).
- **Extended strings**: `x"1 + 2 = {1 + 2}"` evaluates expressions in braces.
- **Additional functions**: `extract`, `css`, `eval`, `join`, `form`,
  `request-combine`, `x:request`, `system`, `read`, `inner-html`,
  `outer-html`, `inner-xml`, `outer-xml`, `match`, `transform`, and the
  logging/action helpers. See the [function reference](functions.md).

Example:

```sh
rxidel page.html -e 'title:=//title' -e 'next:=//a[@rel="next"]/@href'
rxidel page.html -e 'x"There are {count(//li)} items"'
```

### Entity decoding and strings

In `--xquery` and automatic mode, legacy XML entities in the expression source
are decoded once before parsing. In `--xpath` mode they are left as literal
text. This is visible when the expression is a string literal:

```sh
rxidel -e "'&gt;'"          # prints >
rxidel --xquery "'&gt;'"    # prints >
rxidel --xpath "'&gt;'"     # prints &gt;
```

Escaped entities inside direct XML constructors are also decoded by the normal
HTML/XML and XQuery parsing rules. When passing expressions through a shell,
prefer single quotes in POSIX shells and PowerShell to protect `$` variables.

### Limitations in this build

The following XQuery features are not complete and may produce errors or
approximate results:

- Expression `try`/`catch` and pattern destructuring in `let`/`for` are
  implemented; complex multipage catch wildcards may still differ from
  upstream. See [Multipage templates](multipage.md) for the action-level
  `<try>`/`<catch>` model.
- `tumbling window` / `sliding window` evaluate `start`/`end` conditions,
  `at` position variables and the window variable. Previous/next item
  bindings are parsed but not yet exposed.
- XML Schema validation, schema-aware types, XQuery Update Facility operations
  and full static type checking are not implemented. Type annotations are
  supported only as syntactic metadata in most places.
- Explicit `xs:*` constructors preserve annotations for
  `--print-type-annotations` in the measured cases; broader schema type
  metadata remains partial.
- XQuery functions not listed in the [function reference](functions.md) are
  unavailable.
- Versioned CLI aliases and version declarations select syntax modes, but this
  is not a complete XPath 2.0/XQuery 1.0 semantic implementation.

The [compatibility guide](../project/compatibility.md) lists the exact upstream
fixtures that currently differ.

## JSON and JSONiq

JSON input is exposed as the context item and as `$json`:

```sh
rxidel data.json -e '$json'
rxidel data.json -e '($json).items'
rxidel data.json -e '$json?items?*'
```

### Access patterns

The following access forms are supported. Selectors are generally
sequence-transparent, but arrays must be expanded with `()` or `?*` when you
want to iterate their members:

```sh
rxidel data.json -e '$json(10)'            # 10th array member
rxidel data.json -e '$json()'              # all array members as a sequence
rxidel data.json -e '$json("foo")("bar")'  # property calls
rxidel data.json -e '($json).foo.bar'      # dot notation (object properties)
rxidel data.json -e '$json/foo/bar'        # slash notation
rxidel data.json -e '$json?foo?bar'        # XPath 3.1-style lookup
rxidel data.json -e '$json?*'              # all members/properties
rxidel data.json -e '($json).items?*'      # expand an array property
```

Write dot access after parentheses or a literal: `($json).foo.bar` is
supported, while `$json.foo` is not parsed as the same expression by this
implementation. In a loop over an array property, expand the members explicitly:

```sh
rxidel data.json -e 'for $x in ($json).items?* return ($x).name'
```

For a nested structure such as:

```json
{"abc": [[{"xyz": {"u": 1, "v": 2}}], [{"xyz": {"u": 3}}, {"xyz": {"u": 4}}]]}
```

the expression

```sh
rxidel data.json -e '$json("abc")()().xyz/(u,v)'
```

returns `1`, `2`, `3`, `4`.

### JSON modes

The selected mode controls how JSON values are represented and how object and
array constructors behave. The default is `unified`.

| Mode | Behavior highlights |
| --- | --- |
| `unified` (default) | JSON null is represented as an empty sequence; standard map/array-style object and array constructors preserve sequences |
| `standard` | Standard JSON/XPath-oriented mode; bare JSON literals are disabled by default, and some JSON shorthand/dot-notation uses are rejected |
| `jsoniq` | JSONiq array literals flatten item sequences; object properties hold one value, converting empty sequences to null and multi-item sequences to arrays; parsed JSON null is a null item |
| `deprecated` | JSONiq-style array flattening and null items, while object literals keep sequence values |

The parser converts JSON input according to the mode:

- In `unified` and `standard`, a JSON `null` in an array or property becomes an
  empty sequence. `count($json(1))` is therefore `0` for a first member of
  `null`.
- In `jsoniq` and `deprecated`, a JSON `null` remains an item that reports true
  for `jn:is-null(...)`.

The helper functions differ slightly and are useful when porting queries:

| Input source | Null representation |
| --- | --- |
| JSON document (`$json`, context) | Follows `--json-mode` |
| `json(...)` | Follows `--json-mode` |
| `parse-json(...)` | Unified representation (null as empty sequence) |
| `jn:parse-json(...)` | JSONiq representation (`jn:null()` item) |
| `jn:null()` | Explicit null item in all modes |

Examples:

```sh
# Select/construct JSON in the unified mode
rxidel '{"a": 1, "b": [2, 3]}' --json-mode unified -e '($json).a, ($json).b?*'

# JSONiq-style objects and arrays
rxidel '{"a": 1}' --json-mode jsoniq --xquery 'let $x := <a><b>c</b></a>//b return {"b": $x}?b'

# Compare JSON null handling
printf '[null, {"a": null}]' | rxidel --json-mode unified -e 'count($json(1)), jn:is-null($json(1))'
printf '[null, {"a": null}]' | rxidel --json-mode jsoniq -e 'count($json(1)), jn:is-null($json(1))'
```

Options that change JSON parsing and literal recognition:

- `--json-mode MODE` — `standard`, `jsoniq`, `unified` or `deprecated`.
- `--no-json-literals` — disable bare `true`, `false` and `null` literal
  expressions. `--no-json-literals=false` explicitly re-enables them.
- JSON mode `standard` disables bare literals unless
  `--no-json-literals=false` is supplied.
- `--no-json` disables JSON object literals, `[...]` array literals and bare
  JSON literals in expressions; standard `map { ... }`/`array { ... }`
  constructors remain available.
- `--dot-notation=on|off` and `--no-dot-notation` control the Xidel
  `object.property` access syntax.
- `--no-extended-strings` disables `x"..."` extended strings.

The measured standard/unified/JSONiq/deprecated effective-boolean and
string-value fixtures pass; broader JSONiq and legacy-mode approximations are
described in the [compatibility guide](../project/compatibility.md).

### JSON helper functions

The implemented JSON and JSONiq helper families are summarized in the
[function reference](functions.md#json-array-and-map-functions). Useful
examples:

```sh
rxidel data.json -e 'jn:keys($json)'
rxidel data.json -e 'jn:members($json)'
rxidel data.json -e 'jn:size($json)'
rxidel data.json -e 'array:size($json?items)'
rxidel data.json -e 'map:keys($json)'
```

## CSS selectors

CSS selectors extract elements directly. They are convenient when you want the
nodes unchanged or when an attribute/class condition would be verbose in XPath.

```sh
rxidel page.html --css 'a'
rxidel page.html --css 'div.content > a[href^="https"]'
rxidel page.html -e "css('li.item')/@href"
rxidel page.html -f "css('a.next')" -e //title
```

Supported selector features include:

- Type, class and ID selectors; universal selector; attribute existence and
  operators (`=`, `~=`, `|=`, `^=`, `$=`, `*=`).
- Descendant, child, adjacent-sibling and general-sibling combinators.
- Selector lists.
- Structural pseudo-classes: `:first-child`, `:last-child`, `:only-child`,
  `:first-of-type`, `:last-of-type`, `:only-of-type`, `:nth-child()`,
  `:nth-last-child()`, `:nth-of-type()`, `:nth-last-of-type()`, `:empty`,
  `:root`, `:scope`.
- Functional/other pseudo-classes implemented here: `:not()`, `:is()`,
  `:where()`, `:matches()`, `:has()`, `:contains()`, `:lang()`, `:checked`,
  `:disabled`, `:enabled`, `:link`/`:any-link`.

CSS selectors are read-only: they return nodes and cannot rewrite values. Use
XPath/XQuery or patterns when you need to transform data. Interaction
pseudo-classes such as `:hover` or `::before` are outside the scope of a
non-browser extractor and are not implemented.

## Pattern templates

Patterns are stripped-down copies of the page with markers where values should
be read. They are especially useful when one page layout contains several
related values and you want to extract them together.

```html
<!-- page -->
<a class="item" href="/one">First</a>
<a class="item" href="/two">Second</a>
```

```sh
rxidel page.html -e '<a class="item" href="{link:=@href}">{title:=.}</a>+'
```

```text
link := /one
title := First
link := /two
title := Second
```

`{$title}` is shorthand for `title := .`: the marker evaluates its expression
with the surrounding matched element as context and, if it is an assignment,
records the value. A marker inside an attribute value uses the attribute node
as context, so `href="{dest:=.}"` and `href="{$dest}"` read the attribute value.
The older element-relative form `href="{link:=@href}"` remains supported as a
fallback. Other examples:

```sh
# Named assignment with a calculation
rxidel page.html -e '<span class="price">{price:=extract(., "[0-9.]+")}</span>+'

# Attribute marker, unnamed result (reads @href, not the element's text)
rxidel page.html -e '<a class="item" href="{@href}"></a>+'

# Pattern with an explicit loop
rxidel page.html -e '<t:loop><a class="item" href="{url:=@href}">{title:=.}</a></t:loop>'
```

Supported pattern syntax in this implementation:

- Structural element matching by tag and attributes; text-node matching with
  whitespace collapse and case-insensitive fallback.
- Markers `{expression}`, `{$name}`, and `{name := expression}`, including
  markers inside attribute values.
- Repetition operators `?`, `*`, `+`, `{n}`, `{n,m}` and `t:loop`
  (`min`/`max`).
- Control attributes `t:optional` and `t:condition`; commands `t:if`,
  `t:loop`, `t:read` (`var`/`source` capture into a variable), `t:s`,
  `t:match-text` (`starts-with`, `ends-with`, `contains`, `eq`, `matches`/`regex`,
  `list-contains`, `condition`, `case-sensitive`) and `t:element`.
- `class` attributes use whitespace-token matching (case-insensitive), so
  `class="beta"` also matches `class="alpha beta"`.
- Unknown `t:*` commands are treated as transparent wrappers; `t:meta` is
  accepted for compatibility but its matching-policy settings are not
  interpreted.
- Entity references in marker content are decoded once before expression
  parsing.
- A pattern that cannot be matched raises a `pattern matching failed` error.
  Multipage patterns still omit output for optional non-matches.

Output naming rules:

- A pattern containing named assignments and unnamed markers prints unnamed
  values with the default output name (`result`, configurable with
  `--default-variable-name`).
- A pattern with only unnamed markers prints plain values.
- `--hide-variable-names` suppresses the `name := ` labels.
- Multipage patterns label unnamed matches `_result`; see
  [Multipage templates](multipage.md).

Known limitations in the current pattern engine:

- `t:switch`, `t:siblings`, `t:meta` policy settings and template namespace
  tuning are not implemented.
- Attribute values other than `class` are compared literally; the upstream
  `default-text-matching` / `match-text` policy settings are not available.
- Pattern matching is deliberately structural and can be slower than a simple
  XPath on large pages.

## Multipage templates

Multipage action files are documented separately in
[Multipage templates](multipage.md). Use `--template-file FILE` or
`--extract-kind=multipage` to select them. A normal `<action>` expression is not
auto-detected as multipage because it starts with `<` and would otherwise be a
single-page pattern.

## Related pages

- [Functions supported by this build](functions.md)
- [JSON modes and CLI reference](reference.md#json-modes)
- [Following and crawling](following.md)
- [Compatibility guide](../project/compatibility.md)

[Back to documentation index](../README.md)
