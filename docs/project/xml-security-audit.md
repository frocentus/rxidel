# XML security audit

[Documentation index](../README.md) · [Project guide](README.md)

Audit date: **2026-12-19**. Scope: every XML parsing, DTD/entity handling,
XML construction, transformation and serialization path in the Rust codebase.

## Libraries and entry points

Rxidel is written in Rust. It does **not** use Java `DocumentBuilder`,
`SAXParser`, `XMLReader` or `XMLDecoder`, .NET `XmlDocument`/`XDocument`,
Python `lxml`/`xml.etree`, libxml2, libxmljs or fast-xml-parser. It also has no
XSD validator and no XSLT engine.

| Component | Code | Role |
| --- | --- | --- |
| `quick-xml 0.38` plus custom entity handling | `src/dom.rs::parse_xml_document_with_options` | XML/XPath input, `parse-xml()`, templates and constructed XML round-trips |
| `html5ever 0.35` / `markup5ever_rcdom 0.35` | `src/dom.rs::parse_html_document`, `parse_html_fragment`; `parse-html()` | HTML5 input and tolerant fallback; html5ever does not resolve XML external entities or load DTDs |
| Custom XQuery serializer | `src/dom.rs::serialize_node_xml` / `serialize_node_html`; `src/output.rs` | XML/HTML node output and `serialize()` |
| Custom XQuery `transform()` callback engine | `src/xpath/functions.rs::transform_item` | Recursive node transformation; no stylesheet input |
| XPath/XQuery parser and evaluator | `src/xpath/parser.rs`, `eval.rs`, `functions.rs` | Expressions come from the CLI, query files, modules, templates and explicit `eval()` |

## Findings and remediation

| ID | Risk before hardening | Location before fix | Severity | Status |
| --- | --- | --- | --- | --- |
| XML-01 | **Entity-expansion bomb:** DTD entities were expanded recursively with only a nesting-depth check. A branching chain under depth 16 could expand to gigabytes; the document repeated references without any shared byte or count budget. | `src/dom.rs::expand_dtd_entity` | High | **Fixed** – shared expansion budget (4 MiB output, 100,000 expansions) and depth 16 in `EntityBudget` / `expand_dtd_entity` |
| XML-02 | **Non-progress loop on external entity declarations:** `<!ENTITY x SYSTEM "...">` caused the declaration scanner to `continue` without advancing its cursor. `PUBLIC` and malformed declarations had the same class of problem. External entities were not fetched, but a tiny input could hang the process. | `src/dom.rs::extract_dtd_entities` | High | **Fixed** – strict declaration parser, guaranteed forward progress, explicit rejection of `SYSTEM`, `PUBLIC`, external general entities and parameter entities |
| XML-03 | **Unbounded DOM/stack resource use:** no input-byte, element-depth, node-count, total-attribute or per-element-attribute limit. Very deep XML could exhaust the stack in recursive XML serialization; large documents could exhaust memory. HTTP and file loading also buffered bodies before the parser saw them. | `parse_xml_document_with_options`; `HttpClient::fetch`; `Runtime::read_file_source`; `parse_page_content` | High | **Fixed** – limits below are enforced by the parser and before network/file body buffering |
| XML-04 | **Tolerant fallback hid security rejections:** `xml`/`auto` and multipage parsers retried malformed or policy-rejected XML with the HTML parser. That did not expand external entities, but policy failures could become a successful parse instead of a clear rejection. | `src/runtime.rs` XML branch; `src/multipage.rs::parse_document_lenient` | Medium | **Fixed** – `XmlParseError::is_security_error()` marks unsafe/resource errors and callers propagate them without fallback |
| XML-05 | **XML injection through computed nodes:** dynamically computed attribute names were serialized without XML Name validation; comments and processing instructions were emitted verbatim, so `--`, `-->`, `?>` or a crafted attribute name could break out of the node and inject markup. | `src/xpath/eval.rs` computed constructors; `serialize_node_xml` | Medium | **Fixed** – XML Name validation (`XQDY0074`), comment checks (`XQDY0072`), PI target/data checks (`XQDY0041`, `XQDY0026`) and defensive sanitization in the serializer |
| XML-06 | **Unbounded transform recursion:** `transform()` recursed without its own depth guard. | `src/xpath/functions.rs::transform_item` | Low–Medium | **Fixed** – explicit recursion limit of 256 (`XDYN0001`) |
| XML-07 | **XXE via external general entities?** No external entity resolution code existed; external declarations were not added to the entity map. The real defect was the non-progress loop (XML-02), not file disclosure. | `src/dom.rs`, `quick-xml` event handling | Informational | **Verified** by file-entity test: secret file content is never present; external declaration is rejected |
| XML-08 | **SSRF via DTD/XSD/XSLT?** No DTD, XSD or stylesheet is loaded from network. `xsi:schemaLocation`, `xsi:noNamespaceSchemaLocation` and `xml-stylesheet` are inert attributes/PIs. Network access through explicit functions such as `doc()`, `unparsed-text()` and `x:request()` is an intentional query feature, not an XML parser side effect. | DTD/XSD/XSLT searches; HTTP test | Informational | **Verified** with local nonblocking listener: no connection for external DTD, XSD or stylesheet hints |
| XML-09 | **Unsafe deserialization / polymorphic types?** Rust enums and explicit value conversion only; no XML-to-object/type-name deserializer, no reflection-based class loading. | `src/dom.rs`, `src/xpath/eval.rs` | Informational | Not applicable |
| XML-10 | **XPath / XSLT injection via server-side string construction?** No server request parameter is interpolated into an XPath string internally; expressions are authored CLI/query/template inputs, and `eval()` explicitly evaluates a string as code. There is no XSLT engine. | XPath parser/evaluator and callers | Informational / trust boundary | Not a parser flaw. Embedders must pass data as variables (`--variable` / XQuery variables), never concatenate untrusted text into query source |

## Secure defaults after the fix

| Control | Default |
| --- | --- |
| XML input bytes (parser, file precheck, HTTP body cap) | 64 MiB |
| XML element nesting | 512 |
| DOM nodes | 1,000,000 |
| Total attributes | 200,000 |
| Attributes per element | 10,000 |
| DTD declaration bytes | 1 MiB |
| DTD general entity definitions | 1,024 |
| Entity expansion nesting | 16 |
| Total expanded entity bytes per document | 4 MiB |
| Total entity expansions per document | 100,000 |
| `transform()` recursion | 256 |

Definitions and principal checks are in `src/dom.rs` (`MAX_XML_*`, `MAX_DTD_*`,
`MAX_ENTITY_*`). File and HTTP prechecks use the same 64 MiB input limit;
HTTP bodies are read with `Read::take(limit + 1)` so an oversized body is not
first buffered in full.

### Deliberate compatibility exception: internal DTDs

The upstream compatibility substrate requires two internal-DTD fixtures
(`dtd-broken`, `dtd-working`), so **DOCTYPE is not rejected unconditionally**.
The secure-by-default policy is:

- a plain `<!DOCTYPE name>` or an internal subset containing quoted internal
  general entities remains accepted, within the limits above, because it is
  required for the Xidel compatibility baseline;
- external subsets (`SYSTEM`/`PUBLIC` in the DOCTYPE), external general
  entities, parameter entities and malformed entity declarations are rejected
  before quick-xml processes them;
- external entity values are never fetched or expanded;
- expansion is bounded by both a shared output-byte budget and expansion count,
  not merely recursion depth.

If a deployment forbids every DTD regardless of size, add an explicit strict
mode that rejects all DOCTYPE declarations; that is intentionally outside the
current compatibility default.

## Tests

`tests/xml_security.rs` contains six integration tests:

1. XXE with a real file URL through `xml-strict` and `xml`: rejected, secret
   content absent, external DTD rejected with no loopback connection, parameter
   entity rejected.
2. Billion Laughs through `xml-strict` and `xml`: rejected by the entity
   budget quickly and with bounded output.
3. 600-level nesting rejected; 64 MiB + 1 byte input rejected; a small literal
   internal DTD still expands to `working well`.
4. Computed attribute names containing spaces or markup characters, comments
   containing `--`/`-->`, and PI data containing `?>` are rejected; safe
   comment/PI serialization still works.
5. The multipage parser propagates DTD security errors instead of falling back.
6. XSD and stylesheet URL hints are parsed as ordinary XML without a network
   connection.

Verification on 2026-12-19:

- `cargo test --test xml_security`: **6 passed**
- full suite: **71 tests passed, 0 failed**
- upstream compatibility: **534 / 534 fixtures**

## Residual notes

- HTML5 parsing via html5ever is non-expanding and never resolves external XML
  entities. The shared 64 MiB input limit applies, but the XML-specific
  depth/node limits are not applied inside html5ever before its own tree build.
- HTML serialization intentionally emits raw text inside `script`/`style`;
  consumers embedding HTML output in a browser must still apply their normal
  HTML sanitization policy. XML comment/PI/name breakout paths are hardened.
- `xsi:*` hints remain inert. XSD validation and XSLT are unimplemented, so no
  schema/stylesheet document is loaded.
