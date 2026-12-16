//! Explicit local attribution. Neither changed paths nor a matching SHA prove authorship.
use super::{IssueTarget, git, selected_github_repo};
use crate::{
    catalog,
    usage::{self, Ledger},
    worktrees::{self, EditTarget},
};
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, PartialEq, Eq)]
pub struct Context {
    pub(crate) issue: IssueTarget,
    pub(crate) target: EditTarget,
    pub(crate) run: i64,
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) blobs: Vec<Option<String>>,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Review {
    context: Context,
    commit: String,
    tree: String,
    test: Option<i64>,
}
fn oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn file(root: &Path) -> io::Result<PathBuf> {
    Ok(Ledger::local_path()?
        .with_file_name(format!("issue-links-{:016x}.json", usage::project_id(root))))
}

/// Hash observed regular files without writing objects or invoking repository filters.
pub(crate) fn capture(root: &Path, paths: &[PathBuf]) -> io::Result<Vec<Option<String>>> {
    let mut hashes = vec![None; paths.len()];
    let mut files = Vec::new();
    for (index, name) in paths.iter().enumerate() {
        let path = root.join(name);
        if !name
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(io::Error::other("Invalid worktree path"));
        }
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
            Ok(meta) if !meta.is_file() => {
                return Err(io::Error::other("Task link requires ordinary files"));
            }
            _ => {}
        }
        crate::document::checked_path(root, &path)?;
        files.push((index, name));
    }
    for chunk in files.chunks(16) {
        let mut args = ["--no-replace-objects", "hash-object", "--no-filters", "--"]
            .map(std::ffi::OsString::from)
            .to_vec();
        args.extend(chunk.iter().map(|(_, path)| path.as_os_str().to_owned()));
        let out = super::run("git", root, &args).map_err(io::Error::other)?;
        let mut lines = std::str::from_utf8(&out).map_err(io::Error::other)?.lines();
        for (index, _) in chunk {
            hashes[*index] = Some(
                lines
                    .next()
                    .filter(|s| oid(s))
                    .ok_or_else(|| io::Error::other("Cannot fingerprint task files"))?
                    .to_owned(),
            );
        }
        if lines.next().is_some() {
            return Err(io::Error::other("Unexpected Git hash output"));
        }
    }
    Ok(hashes)
}

impl Context {
    pub fn review(&self) -> io::Result<Review> {
        self.review_with(&Ledger::local()?)
    }
    fn review_with(&self, db: &Ledger) -> io::Result<Review> {
        let root = &self.issue.root;
        self.issue.validate(root)?;
        if self.target.project() != root
            || self.issue.issue == 0
            || self.target.base() != self.issue.head
            || self.paths.is_empty()
        {
            return Err(io::Error::other("Task and issue scope differ"));
        }
        let run=db.query("SELECT stamp FROM agent_runs r WHERE project=?1 AND id=?2 AND source=1 AND outcome=1 AND NOT EXISTS(SELECT 1 FROM history_lineage l WHERE l.project=r.project AND l.kind=2 AND l.local_row=r.id)",&[usage::project_id(root),self.run])?;
        let stamp = *run
            .first()
            .ok_or_else(|| io::Error::other("Completed local Codex run unavailable"))?;
        let path = self.target.path();
        let row = worktrees::list(root)
            .map_err(io::Error::other)?
            .into_iter()
            .find(|t| {
                t.path == path
                    && t.owned
                    && t.available
                    && !t.dirty
                    && t.pending_edit.is_none()
                    && t.branch.as_deref() == Some(self.target.branch())
            })
            .ok_or_else(|| {
                io::Error::other(
                    "Commit the changes in the assigned worktree and review its clean branch",
                )
            })?;
        let commit = row.head;
        let read = |args: &[&str]| {
            git(path, &[&["--no-replace-objects"][..], args].concat()).map_err(io::Error::other)
        };
        if !oid(&commit)
            || read(&["rev-list", "--parents", "-n", "1", &commit])?
                != format!("{commit} {}", self.target.head())
        {
            return Err(io::Error::other(
                "Expected one commit directly above the reviewed worktree revision",
            ));
        }
        let tree = read(&["rev-parse", "--verify", &format!("{commit}^{{tree}}")])?;
        let output = super::run(
            "git",
            path,
            &[
                "--no-replace-objects",
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--raw",
                "--no-abbrev",
                "-z",
                self.target.head(),
                &commit,
                "--",
            ]
            .map(Into::into),
        )
        .map_err(io::Error::other)?;
        if output.len() as u64 >= super::LIMIT || !output.ends_with(&[0]) {
            return Err(io::Error::other("Incomplete changed path list"));
        }
        let mut fields = std::str::from_utf8(&output)
            .map_err(io::Error::other)?
            .split_terminator('\0');
        let mut files = Vec::new();
        while let Some(header) = fields.next() {
            let mut parts = header.split_ascii_whitespace();
            let mode = parts
                .nth(1)
                .ok_or_else(|| io::Error::other("Missing Git mode"))?;
            let hash = parts
                .nth(1)
                .filter(|s| oid(s))
                .ok_or_else(|| io::Error::other("Missing Git object ID"))?;
            let name = fields
                .next()
                .ok_or_else(|| io::Error::other("Missing Git path"))?;
            let blob = match mode {
                "000000" => None,
                "100644" | "100755" => Some(hash.to_owned()),
                _ => return Err(io::Error::other("Only regular file changes can be linked")),
            };
            files.push((PathBuf::from(name), blob));
        }
        files.sort();
        if files.len() != self.paths.len()
            || files.len() != self.blobs.len()
            || !files
                .iter()
                .zip(self.paths.iter().zip(self.blobs.iter()))
                .all(|((name, blob), (path, expected))| name == path && blob == expected)
            || read(&["rev-parse", "HEAD"])? != commit
            || selected_github_repo(path).as_ref() != Ok(&self.issue.repository)
        {
            return Err(io::Error::other(
                "Commit contents, worktree or repository differ from the observed task files",
            ));
        }
        let test = db.local_test_for_tree(usage::project_id(path), &tree, stamp)?;
        Ok(Review {
            context: self.clone(),
            commit,
            tree,
            test,
        })
    }
}

impl Review {
    pub fn summary(&self) -> String {
        let ctx = &self.context;
        let tested = self.test.map_or_else(
            || "No verified local tree test".into(),
            |id| format!("Matching local tree · test:{id}"),
        );
        format!(
            "{} #{} · run:{} · {} · {} matching file contents\nCommit {}\nTree {} · {tested}",
            ctx.issue.repository,
            ctx.issue.issue,
            ctx.run,
            ctx.target.branch(),
            ctx.paths.len(),
            self.commit,
            self.tree
        )
    }
    pub fn confirm(&self, current: &Context) -> io::Result<()> {
        self.save(current, &Ledger::local()?, &file(&current.issue.root)?)
    }
    fn save(&self, current: &Context, db: &Ledger, path: &Path) -> io::Result<()> {
        if current != &self.context || current.review_with(db)? != *self {
            return Err(io::Error::other(
                "Task or Git evidence changed. Review again.",
            ));
        }
        let entry = json!({"repository":current.issue.repository,"issue":current.issue.issue,"run":current.run,"commit":self.commit,"tree":self.tree,"test":self.test});
        catalog::update_file(path, |data| {
            let key = format!("run:{}", current.run);
            if data.get(&key).is_some_and(|previous| previous != &entry) {
                return Err(io::Error::other("Run already linked to different evidence"));
            }
            data[key] = entry;
            Ok(())
        })
    }
}
pub fn local_links(root: &Path, repository: &str) -> io::Result<(Vec<Value>, usize)> {
    read_links(&file(root)?, repository)
}
fn read_links(path: &Path, repo: &str) -> io::Result<(Vec<Value>, usize)> {
    let data = catalog::details(path)?;
    let mut rows = vec![];
    let mut skipped = 0;
    for (key, row) in data
        .as_object()
        .ok_or_else(|| io::Error::other("Invalid link store"))?
    {
        if row["repository"] != repo {
            continue;
        }
        let Some(run) = row["run"].as_i64().filter(|n| *n > 0) else {
            skipped += 1;
            continue;
        };
        if *key != format!("run:{run}")
            || !row["commit"].as_str().is_some_and(oid)
            || !row["tree"].as_str().is_some_and(oid)
            || row["issue"].as_u64().unwrap_or(0) == 0
            || (!row["test"].is_null() && row["test"].as_i64().unwrap_or(0) <= 0)
        {
            skipped += 1;
            continue;
        }
        rows.push(row.clone());
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r["run"].as_i64()));
    Ok((rows, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};
    #[test]
    fn issue_link_requires_original_scope_and_rechecks_local_tree_and_run() {
        let scope = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-trace-{}", std::process::id()));
        fs::create_dir(&scope).unwrap();
        let root = scope.join("project");
        fs::create_dir(&root).unwrap();
        let cmd = |dir: &Path, args: &[&str]| {
            let out = Command::new("git")
                .current_dir(dir)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=fixture@local.invalid",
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
        cmd(&root, &["init", "-q", "--template="]);
        cmd(&root, &["commit", "--allow-empty", "-qm", "base"]);
        cmd(
            &root,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/fixture/review.git",
            ],
        );
        let path = worktrees::create(&root, "task/123").unwrap();
        let target = EditTarget::review(&root, &path).unwrap();
        let db = Ledger::open(&scope.join("ledger.db")).unwrap();
        let project = usage::project_id(&root);
        let work = usage::project_id(&path);
        let run = db.start_codex(project).unwrap();
        let issue = IssueTarget {
            root: root.clone(),
            head: target.base().into(),
            repository: "github.com/fixture/review".into(),
            issue: 123,
        };
        let name = "한 글.txt";
        fs::write(path.join(name), "local work").unwrap();
        let ctx = Context {
            issue,
            target,
            run,
            paths: vec![name.into()],
            blobs: capture(&path, &[name.into()]).unwrap(),
        };
        assert!(ctx.review_with(&db).is_err());
        db.finish_codex(project, run, "completed", true, Some(5))
            .unwrap();
        assert!(ctx.review_with(&db).is_err());
        cmd(&path, &["add", name]);
        cmd(&path, &["commit", "-qm", "task"]);
        fs::write(path.join(name), "same path, edited later").unwrap();
        cmd(&path, &["commit", "--amend", "-qam", "different contents"]);
        assert!(ctx.review_with(&db).is_err());
        fs::write(path.join(name), "local work").unwrap();
        cmd(&path, &["commit", "--amend", "-qam", "task"]);
        let tree = git(&path, &["rev-parse", "HEAD^{tree}"]).unwrap();
        db.record_test(project, &tree, Some(0), false, true)
            .unwrap();
        let unchecked = ctx.review_with(&db).unwrap();
        assert_eq!(unchecked.test, None);
        let links = scope.join("links.json");
        db.record_test(work, &tree, Some(0), false, true).unwrap();
        assert!(unchecked.save(&ctx, &db, &links).is_err());
        let candidate = ctx.review_with(&db).unwrap();
        assert_eq!(candidate.test, Some(2));
        db.record_test(work, &tree, Some(1), false, false).unwrap();
        assert!(candidate.save(&ctx, &db, &links).is_err());
        assert!(ctx.review_with(&db).unwrap().test.is_none());
        db.record_test(work, &tree, Some(0), false, true).unwrap();
        let mut substituted = ctx.clone();
        substituted.blobs = vec![Some("a".repeat(40))];
        assert!(substituted.review_with(&db).is_err());
        let mut other = ctx.clone();
        other.paths = vec!["another".into()];
        assert!(other.review_with(&db).is_err());
        let candidate = ctx.review_with(&db).unwrap();
        candidate.save(&ctx, &db, &links).unwrap();
        candidate.save(&ctx, &db, &links).unwrap();
        catalog::update_file(&links, |data| {
            data["bad"] = json!({"repository":ctx.issue.repository,"run":0});
            Ok(())
        })
        .unwrap();
        let (saved, skipped) = read_links(&links, &ctx.issue.repository).unwrap();
        assert_eq!(skipped, 1);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0]["test"], 4);
        assert_eq!(
            saved[0]["commit"],
            git(&path, &["rev-parse", "HEAD"]).unwrap()
        );
        assert!(
            read_links(&links, "github.com/other/repo")
                .unwrap()
                .0
                .is_empty()
        );
        assert!(!fs::read_to_string(&links).unwrap().contains(name));
        cmd(&path, &["commit", "--amend", "-qm", "changed"]);
        assert!(candidate.save(&ctx, &db, &links).is_err());
        assert!(
            ctx.review_with(&db)
                .unwrap()
                .save(&ctx, &db, &links)
                .is_err()
        );
        cmd(
            &root,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/other/repo.git",
            ],
        );
        assert!(ctx.review_with(&db).is_err());
        drop(db);
        fs::remove_dir_all(scope).unwrap();
    }
}
