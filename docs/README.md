# rxidel documentation

`rxidel` is a Rust implementation of the Xidel command-line data extraction
tool. It is designed around the practical Xidel workflow: inspect a page or
API response, extract values with XPath/XQuery, JSONiq/JSON access, CSS or
pattern templates, follow links and forms, and emit the result in human- or
machine-readable formats.

The original Xidel is a Free Pascal application by Benito van der Zander. Its
official homepage and documentation are the behavioral reference for this
project:

- [Xidel homepage](https://www.videlibri.de/xidel.html)
- [Xidel readme](https://www.videlibri.de/xidel_readme.txt)
- [XPath/XQuery function list](https://www.benibela.de/documentation/internettools/xpath-functions.html)
- [Pattern matching reference](https://www.benibela.de/documentation/internettools/extendedhtmlparser.THtmlTemplateParser.html)
- [Multipage template reference](https://www.benibela.de/documentation/internettools/multipagetemplate.TMultiPageTemplate.html)

See [Upstream sources](project/upstream-sources.md) for a complete map of the
pages and links used to write these documents.

## Start here

- **New to the command line?** Read the [user guide](user/README.md), starting
  with [Getting started](user/getting-started.md).
- **Migrating from Xidel?** Read the [compatibility guide](project/compatibility.md)
  and the [CLI reference](user/reference.md).
- **Working on the implementation?** Read the
  [project overview](project/overview.md), [architecture](project/architecture.md)
  and [testing guide](project/testing.md).
- **Looking for a specific feature?** Use the tables below.

## User guide

| Page | Contents |
| --- | --- |
| [Getting started](user/getting-started.md) | Installation, first queries, inputs, formats, stdout and exit codes |
| [Querying and extraction](user/querying.md) | XPath/XQuery, JSON, CSS, patterns, modules and expression selection |
| [Following, grouping and HTTP](user/following.md) | `--follow`, request objects, forms, grouping, crawling, downloads and HTTP options |
| [Output and variables](user/output.md) | Adhoc/XML/HTML/JSON/shell output, assignments, pattern labels and separators |
| [Multipage templates](user/multipage.md) | Action files, page/pattern steps, variables, loops, conditionals and error handling |
| [Function reference](user/functions.md) | Implemented built-in function groups and the most useful Xidel helpers |
| [CLI and globals reference](user/reference.md) | Option table, input formats, JSON modes, global variables and compatibility aliases |
| [FAQ and caveats](user/faq.md) | Common scraping questions, quoting, HTML/table pitfalls and design caveats |

## Project guide

| Page | Contents |
| --- | --- |
| [Project overview](project/overview.md) | Goals, scope, relationship to upstream Xidel and current status |
| [Architecture](project/architecture.md) | Module map, page-centric execution model, DOM/value model and query engine |
| [Compatibility](project/compatibility.md) | Measured compatibility, known gaps, supported approximations and no-op options |
| [Testing](project/testing.md) | Rust test suites, upstream fixture conversion, report and maintenance workflow |
| [Development](project/development.md) | Build requirements, dependencies, conventions and extension points |
| [Upstream sources](project/upstream-sources.md) | Every upstream page consulted and how it maps to the Rust implementation |
| [Upstream issue triage](project/upstream-issues.md) | Relevance and decisions for the open issues in the original project |
| [Feature roadmap](project/roadmap.md) | Remaining gaps, effort/value assessment and recommended implementation order |

## Current compatibility baseline

The upstream `tests/` directory has been converted into a Rust test suite. The
current converted corpus contains:

| Class | Cases | Exact matches | Known gaps | Default test run |
| --- | ---: | ---: | ---: | --- |
| Local Xidel cases | 462 | 462 (100.00%) | 0 | Executed |
| Network-dependent cases | 37 | 37 (100.00%) | 0 | Executed against loopback HTTP mock |
| Upstream file-module cases | 35 | 35 (100.00%) | 0 | Executed in temporary workspace |
| **Total** | **534** | **534 (100.00%)** | **0** | |

The known-gap lists are retained as empty arrays in
[`tools/known_gaps.json`](../tools/known_gaps.json),
[`tools/known_gaps_network.json`](../tools/known_gaps_network.json) and
[`tools/known_gaps_file_module.json`](../tools/known_gaps_file_module.json).
All 534 cases are still executed by the compatibility test, so the figures are
real measurements rather than cherry-picked pass counts. See
[Testing](project/testing.md) and the [compatibility guide](project/compatibility.md).

## Documents and source code

The project is built as both a library and two small binaries:

- `rxidel` — primary binary, source in [`src/main.rs`](../src/main.rs)
- `xidel` — compatibility-name alias, source in [`src/bin/xidel.rs`](../src/bin/xidel.rs)

The implementation is licensed under GPL-3.0-or-later, matching the upstream
project. See [`COPYING`](../COPYING) and the [development guide](project/development.md) for build and contribution details.
