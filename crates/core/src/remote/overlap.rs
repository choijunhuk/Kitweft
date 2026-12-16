//! Read-only file overlap between two open pull requests.
use super::{TIMEOUT, run_with_timeout, selected_github_repo};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

#[derive(PartialEq, Debug)]
struct Revision {
    branch: String,
    base: String,
    head: String,
    count: usize,
}
fn revision(pr: Value, id: u64, slug: &str) -> Result<Revision, String> {
    if pr["number"].as_u64() != Some(id)
        || pr["state"] != "open"
        || !pr["base"]["repo"]["full_name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(slug))
    {
        return Err("Expected an open PR in the selected repository".into());
    }
    let sha = |side: &str| {
        pr[side]["sha"]
            .as_str()
            .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(String::from)
            .ok_or("Missing PR revision")
    };
    Ok(Revision {
        branch: pr["base"]["ref"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            .ok_or("Missing PR base")?
            .into(),
        base: sha("base")?,
        head: sha("head")?,
        count: pr["changed_files"]
            .as_u64()
            .filter(|&n| n <= 3000)
            .ok_or("Incomplete PR file count or more than 3000 files")? as usize,
    })
}

fn compare(
    slug: &str,
    ids: [u64; 2],
    mut get: impl FnMut(&str, bool) -> Result<Value, String>,
) -> Result<String, String> {
    if ids.contains(&0) || ids[0] == ids[1] {
        return Err("Choose two distinct PR numbers".into());
    }
    let urls = ids.map(|id| format!("repos/{slug}/pulls/{id}"));
    let revisions = [
        revision(get(&urls[0], false)?, ids[0], slug)?,
        revision(get(&urls[1], false)?, ids[1], slug)?,
    ];
    let [a, b] = &revisions;
    if a.branch != b.branch {
        return Err("PRs must target the same base branch".into());
    }
    let mut paths = [BTreeSet::new(), BTreeSet::new()];
    for i in 0..2 {
        let count = revisions[i].count;
        let mut current = BTreeSet::new();
        for page in 1..=count.div_ceil(100) {
            let data = get(&format!("{}/files?per_page=100&page={page}", urls[i]), true)?;
            let rows = data
                .as_array()
                .filter(|r| r.len() == (count - current.len()).min(100))
                .ok_or("Incomplete PR file list")?;
            for row in rows {
                let path = |key: &str| {
                    row[key]
                        .as_str()
                        .filter(|p| !p.is_empty() && !p.chars().any(char::is_control))
                        .map(String::from)
                        .ok_or("Invalid PR path")
                };
                let name = path("filename")?;
                if !current.insert(name.clone()) {
                    return Err("Repeated PR file. Refresh and retry".into());
                }
                paths[i].insert(name);
                if row["status"] == "renamed" || !row["previous_filename"].is_null() {
                    paths[i].insert(path("previous_filename")?);
                }
            }
        }
    }
    for i in 0..2 {
        if revision(get(&urls[i], false)?, ids[i], slug)? != revisions[i] {
            return Err("PR changed during comparison. Retry".into());
        }
    }
    let shared = paths[0].intersection(&paths[1]).collect::<Vec<_>>();
    let mut result = format!(
        "{slug} · {} · #{} (base {} → {}) ↔ #{} (base {} → {})\n{} shared paths (including renames) · file overlap only, merge conflicts unverified",
        a.branch,
        ids[0],
        &a.base[..8],
        &a.head[..8],
        ids[1],
        &b.base[..8],
        &b.head[..8],
        shared.len()
    );
    for path in shared.iter().take(30) {
        result.push('\n');
        result.push_str(path)
    }
    if shared.len() > 30 {
        result.push_str(&format!("\n+ {} more", shared.len() - 30))
    }
    Ok(result)
}

pub fn review(root: &Path, ids: [u64; 2]) -> Result<String, String> {
    let repository = selected_github_repo(root)?;
    let slug = repository
        .strip_prefix("github.com/")
        .ok_or("Invalid repository")?;
    let started = std::time::Instant::now();
    let report = compare(slug, ids, |url, files| {
        let filter = if files {
            "map({filename,previous_filename,status})"
        } else {
            "{number,state,changed_files,head:{sha:.head.sha},base:{sha:.base.sha,ref:.base.ref,repo:{full_name:.base.repo.full_name}}}"
        };
        let remaining = TIMEOUT
            .checked_sub(started.elapsed())
            .ok_or("PR comparison timed out")?;
        let bytes = run_with_timeout(
            "gh",
            root,
            &[
                "api".into(),
                "--method".into(),
                "GET".into(),
                url.into(),
                "--jq".into(),
                filter.into(),
            ],
            remaining,
        )?;
        serde_json::from_slice(&bytes).map_err(|_| "Invalid PR response".into())
    })?;
    if selected_github_repo(root)? != repository {
        return Err("Repository changed during comparison".into());
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fixture(mode: &str) -> Result<String, String> {
        let mut reads = 0;
        compare("org/repo", [1, 2], |url, files| {
            let first = url.starts_with("repos/org/repo/pulls/1");
            if files {
                if !first {
                    return Ok(json!([{"filename":"old.rs"}]));
                }
                if url.ends_with("page=1") {
                    return Ok(Value::Array(
                        (0..100)
                            .map(|i| json!({"filename":format!("{i}.rs")}))
                            .collect(),
                    ));
                }
                return Ok(match mode {
                    "short" => json!([]),
                    "duplicate" => json!([{"filename":"0.rs"}]),
                    "missing" => json!([{"filename":"new.rs","status":"renamed"}]),
                    _ => {
                        json!([{"filename":"new.rs","status":"renamed","previous_filename":"old.rs"}])
                    }
                });
            }
            reads += 1;
            Ok(
                json!({"number":if first{1}else{2},"state":"open","changed_files":if first{101}else{1},
                "head":{"sha":if mode=="changed" && reads>2{"a".repeat(40)}else{"b".repeat(40)}},
                "base":{"ref":if mode=="other" && first{"other"}else{"main"},"sha":if first{"c".repeat(40)}else{"d".repeat(40)},"repo":{"full_name":"org/repo"}}}),
            )
        })
    }
    #[test]
    fn follows_pages_and_renames() {
        let report = fixture("ok").unwrap();
        assert!(report.contains("base cccccccc") && report.contains("base dddddddd"));
        assert!(report.contains("1 shared paths") && report.ends_with("\nold.rs"));
    }
    #[test]
    fn rejects_incomplete_or_unstable_pairs() {
        for mode in ["short", "duplicate", "missing", "changed", "other"] {
            assert!(fixture(mode).is_err(), "{mode}")
        }
        assert!(compare("org/repo", [1, 1], |_, _| panic!()).is_err());
    }
}
