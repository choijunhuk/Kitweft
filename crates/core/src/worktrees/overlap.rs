//! Compare edits in the coordinates of the two worktrees' common ancestor.
use super::*;
use std::{collections::BTreeMap, process::Stdio, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Lines(usize, usize),
    InsertionAfter(usize),
    AdjacentAfter(usize),
    PathConflict,
    Separate,
    Manual,
}
#[derive(Debug)]
pub struct Comparison {
    pub base: String,
    pub clean: bool,
    pub paths: Vec<(PathBuf, Vec<Region>)>,
}
const LIMIT: u64 = 8 * 1024 * 1024;
fn read(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(crate::native_tool_path(root))
        .args([
            "--no-pager",
            "--no-replace-objects",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "diff.suppressBlankEmpty=false",
        ])
        .args(args)
        .env_remove("GIT_DIFF_OPTS")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = crate::remote::run_command("git", cmd, Duration::from_secs(20), LIMIT + 1)?;
    if out.len() as u64 > LIMIT {
        return Err("Comparison exceeds 8 MiB. Review smaller changes.".into());
    }
    Ok(out)
}

#[derive(PartialEq, Eq)]
struct Snapshot {
    patch: Vec<u8>,
    untracked: Vec<u8>,
}
fn snapshot(path: &Path, base: &str) -> Result<Snapshot, String> {
    let patch = read(
        path,
        &[
            "diff",
            "--raw",
            "-z",
            "-p",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-color",
            "--ignore-submodules=none",
            "--diff-algorithm=histogram",
            "--inter-hunk-context=0",
            "-U0",
            base,
            "--",
        ],
    )?;
    let untracked = read(
        path,
        &["ls-files", "-z", "--others", "--exclude-standard", "--"],
    )?;
    Ok(Snapshot { patch, untracked })
}

// Odd coordinates are original lines. Even coordinates are gaps between them.
type Range = (usize, usize);
fn range(header: &[u8]) -> Option<Range> {
    let token = header.strip_prefix(b"@@ -")?.split(|b| *b == b' ').next()?;
    let token = std::str::from_utf8(token).ok()?;
    let (line, count) = token.split_once(',').unwrap_or((token, "1"));
    let start = line.parse::<usize>().ok()?.checked_mul(2)?;
    let count = count.parse::<usize>().ok()?;
    if count == 0 {
        return Some((start, start));
    }
    let first = start.checked_sub(1)?;
    Some((first, first.checked_add((count - 1).checked_mul(2)?)?))
}
fn paths(data: &Snapshot) -> Result<BTreeMap<PathBuf, Vec<Range>>, String> {
    let mut out = BTreeMap::new();
    let path = |raw: &[u8]| {
        std::str::from_utf8(raw)
            .map(PathBuf::from)
            .map_err(|_| "Non-UTF-8 Git path")
    };
    if !data.patch.is_empty() {
        let offset = data
            .patch
            .windows(2)
            .position(|w| w == [0, 0])
            .ok_or("Missing Git patch separator")?;
        let mut records = data.patch[..offset].split(|b| *b == 0);
        let mut patches = data.patch[offset + 2..].split(|b| *b == b'\n').peekable();
        while let Some(header) = records.next() {
            let name = path(records.next().ok_or("Incomplete Git path")?)?;
            if !header.starts_with(b":")
                || !patches
                    .next()
                    .is_some_and(|line| line.starts_with(b"diff --git "))
            {
                return Err(
                    "Cannot align Git file headers. Resolve pending conflicts first.".into(),
                );
            }
            let mut ranges = vec![];
            let regular = header.starts_with(b":100") && header.ends_with(b" M");
            while let Some(line) = patches.next_if(|line| !line.starts_with(b"diff --git ")) {
                if regular && line.starts_with(b"@@ ") {
                    let span = range(line).ok_or("Invalid Git hunk")?;
                    if ranges.last().is_some_and(|&(_, end)| end >= span.0) {
                        return Err("Unordered Git hunks".into());
                    }
                    ranges.push(span);
                }
            }
            if out.insert(name, ranges).is_some() {
                return Err("Ambiguous Git path".into());
            }
        }
        if patches.next().is_some() {
            return Err("Unexpected Git patch".into());
        }
    }
    for name in data.untracked.split(|b| *b == 0).filter(|v| !v.is_empty()) {
        out.insert(path(name)?, vec![]);
    }
    Ok(out)
}

fn intersections(mut a: &[Range], mut b: &[Range]) -> Vec<Region> {
    if a.is_empty() || b.is_empty() {
        return vec![Region::Manual];
    }
    let mut hits = Vec::new();
    while let (Some(&(x, y)), Some(&(u, v))) = (a.first(), b.first()) {
        let start = x.max(u);
        let end = y.min(v);
        if start <= end {
            hits.push(if start % 2 == 0 {
                Region::InsertionAfter(start / 2)
            } else {
                Region::Lines(start.div_ceil(2), end.div_ceil(2))
            });
        } else if start - start % 2 == end + end % 2 {
            hits.push(Region::AdjacentAfter(start / 2));
        }
        if y <= v {
            a = &a[1..];
        }
        if v <= y {
            b = &b[1..];
        }
    }
    if hits.is_empty() {
        hits.push(Region::Separate);
    }
    hits
}

fn mark_alias(report: &mut BTreeMap<PathBuf, Vec<Region>>, a: &Path, b: &Path) {
    for path in [a, b] {
        let hits = report.entry(path.to_owned()).or_default();
        if hits.last() != Some(&Region::PathConflict) {
            hits.push(Region::PathConflict);
        }
    }
}

// Probe spelling aliases on the checkout's actual filesystem, without opening file contents.
#[cfg(target_os = "macos")]
fn mac_aliases(
    root: &Path,
    ours: &BTreeMap<PathBuf, Vec<Range>>,
    theirs: &BTreeMap<PathBuf, Vec<Range>>,
    report: &mut BTreeMap<PathBuf, Vec<Region>>,
) {
    use std::os::unix::fs::MetadataExt;
    let identity = |name: &Path| {
        let (_, path) = crate::document::checked_metadata_path(root, &root.join(name)).ok()?;
        let meta = path.symlink_metadata().ok()?;
        Some((meta.dev(), meta.ino()))
    };
    let ids = ours
        .keys()
        .filter(|name| !name.as_os_str().as_encoded_bytes().is_ascii())
        .filter_map(|name| identity(name).map(|id| (id, name)))
        .collect::<BTreeMap<_, _>>();
    if ids.is_empty() {
        return;
    }
    for name in theirs.keys().filter(|name| !ours.contains_key(*name)) {
        if let Some(other) = identity(name).and_then(|id| ids.get(&id)) {
            mark_alias(report, other, name);
        }
    }
}

fn compare_paths(
    left: &BTreeMap<PathBuf, Vec<Range>>,
    right: &BTreeMap<PathBuf, Vec<Range>>,
) -> BTreeMap<PathBuf, Vec<Region>> {
    let mut report = BTreeMap::new();
    for (name, a) in left {
        if let Some(b) = right.get(name) {
            report.insert(name.clone(), intersections(a, b));
        }
    }
    for (a, b) in [(left, right), (right, left)] {
        let folded = b
            .keys()
            .map(|name| (PathBuf::from(name.to_string_lossy().to_lowercase()), name))
            .collect::<BTreeMap<_, _>>();
        for name in a.keys() {
            let key = PathBuf::from(name.to_string_lossy().to_lowercase());
            for parent in key.ancestors() {
                if let Some(other) = folded.get(parent)
                    && name != *other
                {
                    mark_alias(&mut report, name, other);
                    break;
                }
            }
        }
    }
    report
}

pub fn compare(root: &Path, left: &Tree, right: &Tree) -> Result<Comparison, String> {
    if left.path == right.path {
        return Err("Select two different worktrees".into());
    }
    let validate = || -> Result<(), String> {
        let entries = listed(root)?;
        for tree in [left, right] {
            if !tree.available
                || tree.bare
                || tree.path.canonicalize().ok().as_ref() != Some(&tree.path)
                || common(&tree.path)? != common(root)?
                || !entries.iter().any(|(path, branch, head, _, bare)| {
                    !bare && path == &tree.path && branch == &tree.branch && head == &tree.head
                })
            {
                return Err("Worktree or HEAD changed. Refresh before comparing.".into());
            }
        }
        Ok(())
    };
    validate()?;
    let base = String::from_utf8(read(
        root,
        &["merge-base", "--all", &left.head, &right.head],
    )?)
    .map_err(|_| "Invalid Git merge base")?
    .trim()
    .to_owned();
    if !matches!(base.len(), 40 | 64) || !base.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("A unique merge base is required".into());
    }
    let a = snapshot(&left.path, &base)?;
    let b = snapshot(&right.path, &base)?;
    let left_paths = paths(&a)?;
    let right_paths = paths(&b)?;
    let report = compare_paths(&left_paths, &right_paths);
    #[cfg(target_os = "macos")]
    let report = {
        let mut report = report;
        mac_aliases(&left.path, &left_paths, &right_paths, &mut report);
        mac_aliases(&right.path, &right_paths, &left_paths, &mut report);
        report
    };
    let paths = report.into_iter().collect();
    if a != snapshot(&left.path, &base)? || b != snapshot(&right.path, &base)? {
        return Err("Files changed during comparison. Try again.".into());
    }
    validate()?;
    let clean = |tree: &Tree| -> Result<bool, String> {
        Ok(read(
            &tree.path,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=normal",
                "--ignore-submodules=none",
            ],
        )?
        .is_empty())
    };
    Ok(Comparison {
        base,
        paths,
        clean: clean(left)? && clean(right)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compares_lines_gaps_and_invalid_headers() {
        assert_eq!(range(b"@@ -0,0 +1 @@"), Some((0, 0)));
        assert_eq!(range(b"@@ -4 +2 @@"), Some((7, 7)));
        assert_eq!(range(b"@@ -1,4 +2 @@ text"), Some((1, 7)));
        assert!(range(b"@@ -0 +1 @@").is_none());
        assert!(range(b"@@ -99999999999999999999 +1 @@").is_none());
        assert_eq!(
            intersections(&[(0, 0), (3, 9)], &[(0, 0), (5, 5), (8, 8)]),
            [
                Region::InsertionAfter(0),
                Region::Lines(3, 3),
                Region::InsertionAfter(4)
            ]
        );
        assert_eq!(
            intersections(&[(1, 1)], &[(2, 2)]),
            [Region::AdjacentAfter(1)]
        );
        assert_eq!(
            intersections(&[(9, 9)], &[(11, 11)]),
            [Region::AdjacentAfter(5)]
        );
        assert_eq!(
            intersections(&[(0, 0)], &[(1, 1)]),
            [Region::AdjacentAfter(0)]
        );
        assert_eq!(intersections(&[(1, 1)], &[(5, 5)]), [Region::Separate]);
        assert_eq!(intersections(&[(0, 0)], &[(2, 2)]), [Region::Separate]);
        assert_eq!(intersections(&[], &[(1, 1)]), [Region::Manual]);
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn matches_alternate_hangul_spellings_on_the_same_volume() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-alias-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let composed = PathBuf::from("한글.txt");
        let decomposed = PathBuf::from("\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}.txt");
        fs::write(root.join(&composed), "test").unwrap();
        if !root.join(&decomposed).exists() {
            fs::hard_link(root.join(&composed), root.join(&decomposed)).unwrap();
        }
        let mut report = BTreeMap::new();
        mac_aliases(
            &root,
            &BTreeMap::from([(composed, vec![])]),
            &BTreeMap::from([(decomposed, vec![])]),
            &mut report,
        );
        assert_eq!(report.len(), 2);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn reports_portable_case_collisions_and_file_directory_pairs() {
        let left = BTreeMap::from([
            (PathBuf::from("docs"), vec![]),
            (PathBuf::from("Readme.md"), vec![]),
        ]);
        let right = BTreeMap::from([
            (PathBuf::from("DOCS/file"), vec![]),
            (PathBuf::from("README.md"), vec![]),
            (PathBuf::from("unrelated"), vec![]),
        ]);
        let report = compare_paths(&left, &right);
        assert_eq!(report.len(), 4);
        assert!(report.values().all(|hits| hits == &[Region::PathConflict]));
    }
    #[test]
    fn committed_staged_dirty_binary_and_untracked_edits_preserve_both_trees() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-overlap-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.join("main");
        fs::create_dir(&root).unwrap();
        let run = |cwd: &Path, args: &[&str]| {
            let out = Command::new("git")
                .current_dir(crate::native_tool_path(cwd))
                .args([
                    "-c",
                    "user.name=fixture",
                    "-c",
                    "user.email=test@local.invalid",
                    "-c",
                    "core.autocrlf=false",
                    "-c",
                    "core.hooksPath=disabled-hooks",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        run(&root, &["init", "-q", "--template="]);
        for file in ["same", "한 글[1]", "insert"] {
            fs::write(root.join(file), "a\nb\nc\nd\n").unwrap();
        }
        fs::write(root.join("binary"), b"a\0").unwrap();
        run(&root, &["add", "."]);
        run(&root, &["commit", "-qm", "base"]);
        let other = create(&root, "review").unwrap();
        fs::write(root.join("same"), "a\nleft\nc\nd\n").unwrap();
        fs::write(root.join("한 글[1]"), "first\nb\nc\nd\n").unwrap();
        run(&root, &["commit", "-qam", "left"]);
        fs::write(other.join("same"), "a\nright\nc\nd\n").unwrap();
        fs::write(other.join("한 글[1]"), "a\nb\nc\nlast\n").unwrap();
        run(&other, &["add", "same"]);
        for (path, label) in [(&root, "left"), (&other, "right")] {
            fs::write(path.join("insert"), format!("{label}\na\nb\nc\nd\n")).unwrap();
            fs::write(path.join("binary"), format!("{label}\0")).unwrap();
            fs::write(path.join("new"), label).unwrap();
        }
        let rows = list(&root).unwrap();
        let before = git(&other, &["status", "--porcelain"]).unwrap();
        let result = compare(&root, &rows[0], &rows[1]).unwrap();
        assert_eq!(result.paths.len(), 5);
        assert!(!result.clean);
        let hits = |file: &str| {
            &result
                .paths
                .iter()
                .find(|(name, _)| name == Path::new(file))
                .unwrap()
                .1
        };
        assert_eq!(hits("same"), &[Region::Lines(2, 2)]);
        assert_eq!(hits("한 글[1]"), &[Region::Separate]);
        assert_eq!(hits("insert"), &[Region::InsertionAfter(0)]);
        assert_eq!(hits("binary"), &[Region::Manual]);
        assert_eq!(hits("new"), &[Region::Manual]);
        assert_eq!(git(&other, &["status", "--porcelain"]).unwrap(), before);
        run(&other, &["commit", "-qm", "right"]);
        assert!(compare(&root, &rows[0], &rows[1]).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
