//! Documentation integrity checks.
//!
//! The user and project guides are written in Markdown and cross-link each
//! other and the source tree.  This test catches broken local links, stale
//! heading anchors and documentation pages that are no longer reachable from
//! the documentation index.

use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn collect_markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read_dir {}: {}", dir.display(), e));
    for entry in entries {
        let entry = entry.expect("directory entry");
        let path = entry.path();
        if path.is_dir() {
            collect_markdown_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("md") {
            out.push(path);
        }
    }
}

fn slugify_heading(heading: &str) -> String {
    let mut out = String::new();
    let mut in_html_tag = false;
    for ch in heading.chars() {
        if ch == '<' {
            in_html_tag = true;
            continue;
        }
        if ch == '>' {
            in_html_tag = false;
            continue;
        }
        if in_html_tag {
            continue;
        }
        if matches!(ch, '`' | '*' | '_' | '~') {
            continue;
        }
        if ch.is_alphanumeric() || ch == '_' || ch == '-' || ch.is_whitespace() {
            out.extend(ch.to_lowercase());
        }
    }
    out.trim().replace(' ', "-")
}

fn heading_anchors(path: &Path) -> BTreeSet<String> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut anchors = BTreeSet::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let heading = if let Some(rest) = trimmed.strip_prefix("######") {
            Some(rest)
        } else if let Some(rest) = trimmed.strip_prefix("#####") {
            Some(rest)
        } else if let Some(rest) = trimmed.strip_prefix("####") {
            Some(rest)
        } else if let Some(rest) = trimmed.strip_prefix("###") {
            Some(rest)
        } else if let Some(rest) = trimmed.strip_prefix("##") {
            Some(rest)
        } else if let Some(rest) = trimmed.strip_prefix('#') {
            Some(rest)
        } else {
            None
        };
        if let Some(text) = heading {
            anchors.insert(slugify_heading(text));
        }
        for id in explicit_anchors(line) {
            anchors.insert(id);
        }
    }
    anchors
}

fn explicit_anchors(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(pos) = rest.find("<a id=\"") {
        let after = &rest[pos + "<a id=\"".len()..];
        if let Some(end) = after.find('"') {
            out.push(after[..end].to_string());
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    out
}

fn markdown_links(path: &Path) -> Vec<String> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut links = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut rest = line;
        while let Some(pos) = rest.find("](") {
            let after = &rest[pos + 2..];
            let Some(end) = after.find(')') else {
                break;
            };
            let target = after[..end].trim();
            if !target.is_empty() {
                links.push(target.trim_matches(['<', '>']).to_string());
            }
            rest = &after[end + 1..];
        }
    }
    links
}

fn is_external(target: &str) -> bool {
    target.starts_with("http://")
        || target.starts_with("https://")
        || target.starts_with("mailto:")
        || target.starts_with('#')
        || target.is_empty()
}

#[test]
fn documentation_links_resolve_and_pages_are_reachable() {
    let root = manifest_dir();
    let mut files = Vec::new();
    collect_markdown_files(&root.join("docs"), &mut files);
    files.push(root.join("README.md"));
    let corpus_readme = root.join("tests").join("upstream_corpus").join("README.md");
    if corpus_readme.is_file() {
        files.push(corpus_readme);
    }
    files.sort();

    let mut problems = Vec::new();
    let mut docs_graph: Vec<(PathBuf, PathBuf)> = Vec::new();

    for file in &files {
        for target in markdown_links(file) {
            if is_external(&target) {
                continue;
            }
            let (path_part, anchor) = match target.split_once('#') {
                Some((path, anchor)) => (path, Some(anchor)),
                None => (target.as_str(), None),
            };
            if path_part.is_empty() {
                continue;
            }
            let resolved = file.parent().unwrap_or_else(|| Path::new(".")).join(path_part);
            if !resolved.exists() {
                problems.push(format!(
                    "{}: missing link target `{}`",
                    file.strip_prefix(&root).unwrap_or(file).display(),
                    target
                ));
                continue;
            }
            if let Some(anchor) = anchor {
                if resolved.extension().and_then(|e| e.to_str()) == Some("md") {
                    let anchors = heading_anchors(&resolved);
                    if !anchors.contains(anchor) {
                        problems.push(format!(
                            "{}: missing anchor `#{}` in `{}`",
                            file.strip_prefix(&root).unwrap_or(file).display(),
                            anchor,
                            resolved.strip_prefix(&root).unwrap_or(&resolved).display()
                        ));
                    }
                }
            }
            if resolved.extension().and_then(|e| e.to_str()) == Some("md") {
                docs_graph.push((file.clone(), resolved));
            }
        }
    }

    // Every documentation page below docs/ must be reachable from the
    // documentation index via local Markdown links.
    let index = root.join("docs").join("README.md");
    let docs_root = root.join("docs");
    let mut reachable: BTreeSet<PathBuf> = BTreeSet::new();
    let mut queue = VecDeque::new();
    if index.is_file() {
        reachable.insert(index.canonicalize().unwrap_or(index.clone()));
        queue.push_back(index);
    }
    while let Some(current) = queue.pop_front() {
        let current_canon = current.canonicalize().unwrap_or_else(|_| current.clone());
        for (from, to) in &docs_graph {
            if from.canonicalize().unwrap_or_else(|_| from.clone()) != current_canon {
                continue;
            }
            let to_canon = to.canonicalize().unwrap_or_else(|_| to.clone());
            if reachable.insert(to_canon.clone()) && to_canon.starts_with(docs_root.canonicalize().unwrap_or_else(|_| docs_root.clone())) {
                queue.push_back(to.clone());
            }
        }
    }
    for file in &files {
        if !file.starts_with(&docs_root) {
            continue;
        }
        let canon = file.canonicalize().unwrap_or_else(|_| file.clone());
        if !reachable.contains(&canon) {
            problems.push(format!(
                "{}: documentation page is not reachable from docs/README.md",
                file.strip_prefix(&root).unwrap_or(file).display()
            ));
        }
    }

    assert!(
        files.iter().any(|p| p.ends_with("docs/README.md")),
        "documentation index is missing"
    );
    assert!(
        files.iter().any(|p| p.ends_with("docs/user/README.md")),
        "user guide index is missing"
    );
    assert!(
        files.iter().any(|p| p.ends_with("docs/project/README.md")),
        "project guide index is missing"
    );
    assert!(
        problems.is_empty(),
        "documentation problems:\n{}",
        problems.join("\n")
    );
}
