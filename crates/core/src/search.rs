//! Bounded local search. No external tools, hidden files or generated trees.
use crate::{document::Document, project::entries};
use std::{
    collections::BTreeSet,
    io,
    ops::Range,
    path::{Path, PathBuf},
};

pub struct Hit {
    pub path: PathBuf,
    pub line: usize,
    pub range: Range<usize>,
    pub preview: String,
    pub matched: String,
}
#[derive(Default)]
pub struct Matches {
    pub hits: Vec<Hit>,
    pub skipped: usize,
    pub limited: bool,
}
pub struct Replacement {
    document: Document,
    query: String,
    replacement: String,
    updated: String,
    pub count: usize,
}

impl Replacement {
    pub fn preview(
        root: &Path,
        path: &Path,
        expected: &str,
        query: &str,
        replacement: &str,
    ) -> io::Result<Self> {
        if query.is_empty() || query.len() > 4096 || query.contains(['\n', '\r']) {
            return Err(io::Error::other("Enter a single line up to 4096 bytes"));
        }
        let document = Document::open(root, path)?;
        if document.text() != expected {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "file changed outside the editor",
            ));
        }
        if document.text().len() > 2 * 1024 * 1024 || document.text().contains('\0') {
            return Err(io::Error::other("Select a text file under 2 MiB"));
        }
        let original = document.text();
        let count = original.matches(query).count();
        let retained = original.len() - count * query.len();
        let size = retained.saturating_add(count.saturating_mul(replacement.len()));
        if size > 2 * 1024 * 1024 || replacement.len() > 4096 || replacement.contains('\0') {
            return Err(io::Error::other("Replacement exceeds the text edit limit"));
        }
        let updated = original.replace(query, replacement);
        Ok(Self {
            document,
            query: query.to_owned(),
            replacement: replacement.to_owned(),
            updated,
            count,
        })
    }

    pub fn matches(&self, current: &Document, query: &str, replacement: &str) -> bool {
        self.query == query
            && self.replacement == replacement
            && self.document.path() == current.path()
            && self.document.text() == current.text()
    }

    pub fn apply(mut self) -> io::Result<Document> {
        self.document.save(&self.updated)?;
        Ok(self.document)
    }
}
pub fn search(root: &Path, query: &str) -> io::Result<Matches> {
    search_impl(root, query, false, None)
}

pub fn symbols(root: &Path, query: &str) -> io::Result<Matches> {
    search_impl(root, query, true, None)
}
pub(crate) fn search_selected(
    root: &Path,
    query: &str,
    symbol: bool,
    paths: &BTreeSet<PathBuf>,
) -> io::Result<Matches> {
    search_impl(root, query, symbol, Some(paths))
}

fn symbol_at<'a>(line: &'a str, extension: &str) -> Option<(usize, &'a str)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with(['#', '/']) {
        return None;
    }
    let offset = line.len() - trimmed.len();
    let prefixes: &[&str] = match extension {
        "rs" => &[
            "pub(crate) async fn ",
            "pub(crate) fn ",
            "pub async fn ",
            "pub fn ",
            "async fn ",
            "fn ",
            "pub struct ",
            "struct ",
            "pub enum ",
            "enum ",
            "pub trait ",
            "trait ",
        ],
        "py" => &["async def ", "def ", "class "],
        "js" | "jsx" | "ts" | "tsx" => &[
            "export default function ",
            "export async function ",
            "export function ",
            "async function ",
            "function ",
            "export class ",
            "class ",
            "export const ",
            "const ",
        ],
        "go" => &["func ", "type "],
        _ => return None,
    };
    let (prefix, mut rest) = prefixes
        .iter()
        .find_map(|prefix| trimmed.strip_prefix(prefix).map(|rest| (*prefix, rest)))?;
    let mut start = offset + prefix.len();
    if extension == "go" && prefix == "func " && rest.starts_with('(') {
        let (_, tail) = rest.split_once(')')?;
        start += rest.len() - tail.len();
        let trimmed_tail = tail.trim_start();
        start += tail.len() - trimmed_tail.len();
        rest = trimmed_tail;
    }
    let name = rest
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .next()?;
    if name.is_empty() {
        return None;
    }
    Some((start, name))
}

fn search_impl(
    root: &Path,
    query: &str,
    symbol: bool,
    only: Option<&BTreeSet<PathBuf>>,
) -> io::Result<Matches> {
    crate::policy::check(root, crate::policy::Action::EditorRead)?;
    if query.is_empty() || query.len() > 4096 || query.contains(['\n', '\r']) {
        return Err(io::Error::other("Enter a single line up to 4096 bytes"));
    }
    let mut result = Matches::default();
    let root = root.canonicalize()?;
    let mut folders = vec![root.clone()];
    let mut scanned = 0;
    let mut bytes = 0;
    while let Some(dir) = folders.pop() {
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
            || !dir.canonicalize().is_ok_and(|p| p.starts_with(&root))
        {
            result.skipped += 1;
            continue;
        }
        let files = match entries(&dir) {
            Ok(v) => v,
            Err(e) if dir == root => return Err(e),
            Err(_) => {
                result.skipped += 1;
                continue;
            }
        };
        for path in files {
            scanned += 1;
            if scanned > 30000 || bytes >= 128 * 1024 * 1024 {
                result.limited = true;
                crate::policy::check(&root, crate::policy::Action::EditorRead)?;
                return Ok(result);
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with('.') || matches!(name.as_ref(), "vendor" | "build" | "dist") {
                continue;
            }

            let Ok(meta) = path.symlink_metadata() else {
                result.skipped += 1;
                continue;
            };
            if meta.is_dir() {
                folders.push(path);
                continue;
            }
            if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
                result.skipped += 1;
                continue;
            }
            if only.is_some_and(|only| !only.contains(&path)) {
                continue;
            }
            bytes += meta.len();
            let Ok(doc) = Document::open(&root, &path) else {
                result.skipped += 1;
                continue;
            };
            if doc.text().contains('\0') {
                result.skipped += 1;
                continue;
            }
            let mut base = 0;
            for (number, line) in doc.text().split_inclusive('\n').enumerate() {
                let extension = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or_default();
                let matches = if symbol {
                    symbol_at(line, extension)
                        .into_iter()
                        .filter(|(_, name)| name.to_lowercase().contains(&query.to_lowercase()))
                        .map(|(index, name)| (index, name.len()))
                        .collect::<Vec<_>>()
                } else {
                    line.match_indices(query)
                        .map(|(index, _)| (index, query.len()))
                        .collect::<Vec<_>>()
                };
                for (index, length) in matches {
                    let start = base + index;
                    let left = line[..index]
                        .char_indices()
                        .rev()
                        .nth(54)
                        .map_or(0, |(pos, _)| pos);
                    result.hits.push(Hit {
                        path: path.clone(),
                        line: number + 1,
                        range: start..start + length,
                        preview: line[left..].trim().chars().take(180).collect(),
                        matched: line[index..index + length].to_owned(),
                    });
                    if result.hits.len() == 500 {
                        result.limited = true;
                        crate::policy::check(&root, crate::policy::Action::EditorRead)?;
                        return Ok(result);
                    }
                }
                base += line.len();
            }
        }
    }
    crate::policy::check(&root, crate::policy::Action::EditorRead)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    #[test]
    fn symbol_search_selects_name_bytes_and_excludes_generated_files() {
        let root = std::env::temp_dir().join(format!("kw-symbol-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("target")).unwrap();
        std::fs::write(
            root.join("main.rs"),
            "// fn hidden() {}\n// 🦀\npub async fn parse_한글() {}\nfn parse_data() {}\n",
        )
        .unwrap();
        std::fs::write(root.join("target/bad.rs"), "fn parse_bad() {}").unwrap();
        std::fs::write(root.join("more.py"), "def parse_file():\n    pass\n").unwrap();
        std::fs::write(root.join("more.go"), "func (r *Thing) ParseGo() {}\n").unwrap();
        let hits = super::symbols(&root, "parse").unwrap().hits;
        assert_eq!(hits.len(), 4);
        let rust = hits
            .iter()
            .find(|hit| hit.path.ends_with("main.rs") && hit.line == 3)
            .unwrap();
        let text = std::fs::read_to_string(&rust.path).unwrap();
        assert_eq!(&text[rust.range.clone()], "parse_한글");
        assert_eq!(rust.matched, "parse_한글");
        let go = hits
            .iter()
            .find(|hit| hit.path.ends_with("more.go"))
            .unwrap();
        assert_eq!(
            &std::fs::read_to_string(&go.path).unwrap()[go.range.clone()],
            "ParseGo"
        );
        let shifted = format!("prefix\n{}", text);
        assert_ne!(shifted.get(rust.range.clone()), Some(rust.matched.as_str()));
        assert!(super::symbols(&root, "").is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn reviewed_replace_refuses_stale_file() {
        let root = std::env::temp_dir().join(format!("kw-replace-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("text.rs");
        std::fs::write(&file, "한글 한글\n").unwrap();
        let preview =
            super::Replacement::preview(&root, &file, "한글 한글\n", "한글", "🦀").unwrap();
        assert_eq!(preview.count, 2);
        assert!(!preview.matches(&preview.document, "한글", "different"));
        let large = root.join("large.txt");
        let input = "a".repeat(1024);
        std::fs::write(&large, &input).unwrap();
        assert!(
            super::Replacement::preview(&root, &large, &input, "a", &"x".repeat(4096)).is_err()
        );
        assert_eq!(preview.updated, "🦀 🦀\n");
        std::fs::write(&file, "someone changed it\n").unwrap();
        assert!(preview.apply().is_err());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "someone changed it\n"
        );
        assert!(
            super::Replacement::preview(&root, &file, "한글 한글\n", "changed", "saved").is_err()
        );
        super::Replacement::preview(&root, &file, "someone changed it\n", "changed", "saved")
            .unwrap()
            .apply()
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "someone saved it\n"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn matches_keep_byte_offsets_without_searching_hidden_or_generated_files() {
        let root = std::env::temp_dir().join(format!("kw-find-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("target")).unwrap();
        for file in ["file.rs", ".env", "target/main"] {
            std::fs::write(root.join(file), "x\r\n한글🦀 한글").unwrap()
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let matches = super::search(&root, "한글").unwrap();
        assert_eq!(matches.hits.len(), 2);
        assert!(!matches.limited);
        assert_eq!(matches.hits[1].range, 14..20);
        assert_eq!(matches.hits[0].line, 2);
        assert!(super::search(&root, "").is_err());
        std::fs::write(root.join("full"), "a".repeat(501)).unwrap();
        assert!(super::search(&root, "a").unwrap().limited);
        std::fs::remove_dir_all(root).unwrap();
    }
}
