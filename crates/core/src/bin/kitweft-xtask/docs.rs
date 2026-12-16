//! Offline checks for the inline links, heading anchors and static assets used by Kitweft.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn anchor(text: &str, id: &str) -> bool {
    text.contains(&format!("id=\"{id}\""))
        || text.lines().any(|line| {
            let Some(title) = line
                .strip_prefix('#')
                .and_then(|s| s.trim_start_matches('#').strip_prefix(' '))
            else {
                return false;
            };
            let slug = title
                .trim()
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
                .collect::<String>()
                .replace(' ', "-");
            slug == id
        })
}

fn target(root: &Path, from: &Path, url: &str) -> io::Result<()> {
    let (path, id) = url.split_once('#').unwrap_or((url, ""));
    if path.contains(':') || path.starts_with(['/', '\\']) {
        return Err(io::Error::other("expected relative link"));
    }
    let mut file = if path.is_empty() {
        from.to_owned()
    } else {
        from.parent().unwrap().join(path)
    };
    if path.ends_with('/') {
        file.push("index.html");
    }
    let file = file.canonicalize()?;
    if !file.starts_with(root) || !file.is_file() {
        return Err(io::Error::other("not a repository file"));
    }
    if !id.is_empty() && !anchor(&fs::read_to_string(file)?, id) {
        return Err(io::Error::other("unknown anchor"));
    }
    Ok(())
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect(&entry.path(), files)?;
        } else if kind.is_file()
            && matches!(
                entry.path().extension().and_then(|v| v.to_str()),
                Some("md" | "html")
            )
        {
            files.push(entry.path());
        }
    }
    Ok(())
}

pub fn check(root: &Path) -> io::Result<()> {
    let root = root.canonicalize()?;
    let mut files = vec![root.join("README.md"), root.join("README.ko.md")];
    collect(&root.join("docs"), &mut files)?;
    files.sort();
    let mut count = 0;
    let mut errors = Vec::new();
    for file in &files {
        let body = fs::read_to_string(file)?;
        let mut fenced = false;
        for (i, line) in body.lines().enumerate() {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
                continue;
            }
            if fenced {
                continue;
            }
            for (open, close) in [("](", ')'), ("href=\"", '"'), ("src=\"", '"')] {
                for part in line.split(open).skip(1) {
                    let Some((url, _)) = part.split_once(close) else {
                        continue;
                    };
                    if url.starts_with("https://")
                        || url.starts_with("http://")
                        || url.starts_with("mailto:")
                    {
                        continue;
                    }
                    count += 1;
                    if let Err(e) = target(&root, file, url) {
                        errors.push(format!("{}:{} {url} ({e})", file.display(), i + 1));
                    }
                }
            }
        }
    }
    if !errors.is_empty() {
        return Err(io::Error::other(errors.join("\n")));
    }
    eprintln!("Checked {count} local links in {} documents", files.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_targets_and_anchors() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let from = root.join("README.md");
        assert!(target(&root, &from, "docs/Kitweft.md#alpha").is_ok());
        assert!(target(&root, &from, "#checks").is_ok());
        assert!(target(&root, &from, "docs/site/").is_ok());
        for bad in [
            "#missing-heading",
            "docs/missing-kitweft.md",
            "../",
            "/etc/hosts",
            "file:///tmp",
        ] {
            assert!(target(&root, &from, bad).is_err());
        }
    }
}
