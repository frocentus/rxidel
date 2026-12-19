# Multipage templates

[Documentation index](../README.md) · [User guide](README.md) · [Previous: Output](output.md) · [Next: Function reference](functions.md)

A multipage template is an XML/HTML action file that describes a sequence of
requests, pattern matches, assignments, loops and conditionals. It is the tool
to use when one extraction needs several pages, for example fetching a search
result page, following each result link and combining the details.

The upstream reference is
[TMultiPageTemplate](https://www.benibela.de/documentation/internettools/multipagetemplate.TMultiPageTemplate.html).
This page documents the action subset implemented by `rxidel`.

## Selecting and running a template

```sh
# From a file
rxidel --template-file actions.xml

# Inline, with the explicit kind
rxidel --extract-kind=multipage --extract '<action><page url="page.html"/><pattern><title>{.}</title></pattern></action>'

# Select one action, or several comma-separated actions
rxidel --template-action fetch,details --template-file actions.xml
rxidel --template-action 'optionalAction?' --template-file actions.xml
```

`--template-file FILE` sets the extraction kind to multipage and records the
file's directory as the base for relative pattern/page references.
`--extract-kind=multipage` is required when an action is passed inline; an
inline `<action>` would otherwise be parsed as a single-page pattern.

When `--template-action` is omitted, the first `<action>` is run. Action names
are matched against the `id` attribute. A name ending in `?` is optional: a
missing optional action is skipped. Multiple action names run in order.
`--template-action` is a sticky/modifier option like `--extract-kind`: when
you also want to add a later extraction (for example `--xquery '$body'`),
place `--template-action` before the template extraction:

```sh
rxidel --template-action fetch,details --template-file actions.xml --xquery '$body'
```

If no extraction follows, a trailing `--template-action` applies to the
immediately preceding extraction instead:

```sh
rxidel --template-file actions.xml --template-action fetch,details
```

A template root must be `<action>` or `<actions>` (or a wrapper containing
action children). Actions contain the elements listed below.

## Elements

### `<page>`

```xml
<page url="https://example.com/search?q=rust">
  <post name="page">2</post>
  <template><a href="{link:=@href}">{.}</a>*</template>
</page>
```

- `url` is required (after variable interpolation). Relative page URLs are
  resolved against the template directory first and then against the previous
  page's URL/path when needed.
- `test="XPath"` skips the page when the effective boolean value is false.
- `method="POST"` sets the HTTP method. If `<post>` children are present and no
  method is given, the request is POSTed.
- `<post name="NAME">text</post>` (or `<post name="NAME" value="..."/>`) adds a
  URL-encoded form field named `NAME`; a `<post>` without `name` contributes
  raw post data. Multiple post children are joined with `&`.
- `<header name="NAME">value</header>` (or `value="..."`) adds a request header.
  Command-line HTTP options (headers, user-agent, proxy, timeout, CA settings,
  retry rules, cookies and so on) are inherited by page requests.
- Child `<pattern>` / `<template>` elements are applied to the loaded page.
- `templateFile="path"` loads a pattern from a file and applies it to the page.
- A `<json>` element is accepted as an alias for `<page>`; JSON content is still
  detected from the response.
- A `<page url="{$requestObject}">` URL expression that yields an object is
  treated as a request object (`url`, `method`, `post`, `headers`, timeout/CA
  and error-handling properties).

### `<pattern>` / `<template>`

```xml
<pattern>
  <article><h2>{title:=.}</h2><a href="{url:=@href}"></a></article>+
</pattern>

<pattern href="patterns/article.html"/>
```

`<pattern>` applies a single-page pattern to the current page. The pattern can
be inline content or loaded with `href` (relative to the template directory).
The `name` attribute is accepted but not used semantically.

Unnamed pattern results are labelled `_result` in multipage output; named
markers keep their variable names.

### `<variable>`

```xml
<variable name="next">concat($base, "/page/", $page + 1)</variable>
<variable name="obj">{"url": "https://example.com/api", "method": "GET"}</variable>
```

`name` is required. With a `value` attribute, the variable is set to that
literal string value (for example `value="hello world"`); otherwise the
element's text is evaluated as an XPath/XQuery expression with the current
page as context and assigned to a global variable.
A `test` attribute can guard the assignment.

Variables assigned by a template are not automatically printed. Read them with
an extraction after the template:

```sh
rxidel --template-file actions.xml -e '$next'
rxidel --template-file actions.xml --xquery '$next'
```

### `<loop>`

```xml
<loop var="url" list="$links">
  <page url="{$url}">
    <template><title>{.}</title></template>
  </page>
</loop>
```

`list` evaluates to a sequence; `var` is bound to each item for one iteration.
A `test` attribute without a list runs the children while the condition is
true. When both `list` and `test` are present, each bound item is tested and
the loop stops at the first false condition. A safety limit rejects loops that
exceed one million iterations.

### `<if>` and `<choose>`

```xml
<if test="$page &lt; 10">
  <page url="..."/>
</if>

<choose>
  <when test="$kind = 'json'">
    <s>$json</s>
  </when>
  <when test="$kind = 'html'">
    <pattern><title>{.}</title></pattern>
  </when>
  <otherwise>
    <s>error("unknown kind")</s>
  </otherwise>
</choose>
```

`<if>` executes its children when its `test` expression has effective boolean
value true. `<choose>` uses the first `<when test="...">` that is true, or
`<otherwise>` if none matches.

### `<s>`, `<expression>`, `<stmt>`

These names are aliases for a statement element. Its text is evaluated as an
XPath/XQuery expression; the result is discarded and variable assignments made
inside the expression update the global state. An optional `test` attribute
guards execution.

```xml
<s>$count := count(//row)</s>
<s>page := $page + 1</s>
```

This is the usual way to compute values that later pages or patterns use.

<a id="try-catch"></a>

### `<try>` / `<catch>`

```xml
<try>
  <page url="https://example.com/maybe-missing"/>
  <s>$found := true()</s>
  <catch errors="http:404">
    <s>$found := false()</s>
  </catch>
  <catch errors="http">
    <s>$networkError := true()</s>
  </catch>
</try>
```

If a non-`<catch>` child raises an error, the first matching `<catch>` runs.
`errors` is a whitespace-separated list of rules; a `<catch>` without an
`errors` attribute matches any error, and an empty list matches none. Supported
rules include:

- `err:CODE`, `*:CODE`, `err:*`, `*:*` and `*` for XPath/XQuery errors;
- exact HTTP forms such as `http`, `http:404`, `http404`;
- partial HTTP wildcards such as `http:4*`, `http:4xx` and `http:*`.

HTTP errors are in the template (`pxp`) namespace, so `pxp:*` catches them and
`err:*` does not. If no catch matches, the error propagates and the run fails.

### `<call>`

```xml
<call action="fetch-detail"/>
<call action="optional-step?"/>
```

The named action is executed as a nested action. An action name ending in `?`
is optional: if it does not exist, the call is skipped. Otherwise a missing
action is an error. Recursive calls are limited (64 levels in this build).
`<call>` does not itself change the template's action selection; use
`x:call-action()` inside an expression for dynamic invocation.

### Action discovery and unknown wrappers

The accepted container elements are `<action>` and `<actions>`. Unknown wrapper
elements are traversed transparently, so simple grouping wrappers do not break
a template. `<include href="file"/>` loads another XML template fragment and
executes its elements in place. `<page>`/`<json>`, `<header>` and the variable
`value` form are also supported.

## Variable interpolation

Inside the string attributes of `<page>` (and `<post>` text) and `<call>`
action names, `{expression}` is evaluated in the current context and replaced
with the concatenated string value of the result:

```xml
<page url="https://example.com/items?page={$page}">
  <post name="query">{$query}</post>
</page>

<call action="details-{$kind}"/>
```

`{{` and `}}` produce literal braces. The expression is evaluated with the
current page as context and sees global variables from earlier steps.

## Calling actions from XQuery

When a multipage template is active, expressions can invoke its actions:

```xquery
x:call-action("details")
x:call-action("optional-step?")
x:has-action("details")
```

`x:call-action` returns any value events produced by the action; assignments
are logged and become visible to the surrounding expression. `x:has-action`
returns a boolean. `--template-file` (or `--extract-kind=multipage`) must have
made a template active before these calls.

Example:

```sh
rxidel --template-file actions.xml --xquery 'x:call-action("fetch"), $result'
```

## Complete example

`actions.xml`:

```xml
<actions>
  <action id="fetch">
    <variable name="page">1</variable>
    <page url="https://example.com/search?page={$page}">
      <template>
        <article>
          <h2>{title:=.}</h2>
          <a href="{url:=@href}"></a>
        </article>+
      </template>
    </page>
  </action>

  <action id="details">
    <loop var="u" list="$url">
      <page url="{$u}">
        <template><div class="body">{body:=.}</div></template>
      </page>
    </loop>
  </action>
</actions>
```

```sh
rxidel --template-file actions.xml --template-action fetch,details
```

Pattern markers in the actions emit their values. To print a variable computed
by the template in an additional extraction, put the action selection before
the template file so it also applies when a later `--xquery`/`-e` is present:

```sh
rxidel --template-action fetch,details --template-file actions.xml --xquery '$body'
```

Alternatively, call an action dynamically with `x:call-action()` from within
the expression.

## Template results and errors

- A successful `<pattern>` emits its named values and unnamed `_result`
  events. `<variable>` and `<s>` assignments are retained in global state but
  are not emitted unless an action is called through `x:call-action` or an
  extraction reads them.
- A page load or expression error that is not caught aborts the extraction and
  the process exits with status `1`.
- A `<page>` `test`/`<if>`/`<choose>` condition that is false skips the step
  rather than reporting an error.
- HTTP status handling follows the normal request rules; the template
  `<try>/<catch>` mechanism can catch the resulting error.

## Known limitations

- Template actions may use the global variable store, so names from one action
  are visible to later actions. Avoid accidental collisions between actions.
- Request-object fields beyond the common URL/method/body/header/error/timeout
  and CA properties are not applied to multipage pages.
- The upstream deeper action semantics (for example dynamic variable changelogs
  and some template control constructs) are not complete.

See the [function reference](functions.md) for `x:call-action`, `x:has-action`
and related helpers, and the [compatibility guide](../project/compatibility.md)
for the current upstream test baseline.

[Back to documentation index](../README.md)
