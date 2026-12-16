//! SQLite is a rebuildable local index. Project metadata JSON remains authoritative.
use super::*;
use crate::usage::{Ledger, project_id};

pub fn direct_counts(
    root: &Path,
    items: &[Project],
    metadata: &serde_json::Value,
) -> BTreeMap<PathBuf, usize> {
    let available = items
        .iter()
        .map(|item| item.path.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut counts = BTreeMap::new();
    for child in items {
        let Some(parent) = metadata[child.path.to_string_lossy().as_ref()]["parent"].as_str()
        else {
            continue;
        };
        let parent = Path::new(parent);
        if parent.starts_with(root) && parent != child.path && available.contains(parent) {
            *counts.entry(parent.to_owned()).or_insert(0) += 1;
        }
    }
    counts
}

pub fn counts(
    settings: &Path,
    root: &Path,
    items: &[Project],
    metadata: &serde_json::Value,
) -> io::Result<BTreeMap<PathBuf, usize>> {
    let root = root.canonicalize()?;
    if !metadata.is_object()
        || !settings.is_absolute()
        || settings.is_symlink()
        || !settings.is_dir()
        || items.len() > 10_000
    {
        return Err(io::Error::other(
            "Invalid relation settings or project count",
        ));
    }
    let db_path = settings.canonicalize()?.join("project-relations.sqlite");
    if db_path.is_symlink() {
        return Err(io::Error::other("Relation index is linked"));
    }
    let mut parents = BTreeMap::<i64, i64>::new();
    let mut paths = BTreeMap::<i64, PathBuf>::new();
    for item in items {
        if !item.path.starts_with(&root) || !item.path.is_dir() {
            continue;
        }
        let id = project_id(&item.path);
        if paths.insert(id, item.path.clone()).is_some() {
            return Err(io::Error::other("Project hash collision"));
        }
    }
    let by_path = paths
        .iter()
        .map(|(id, path)| (path.clone(), *id))
        .collect::<BTreeMap<_, _>>();
    for (id, path) in &paths {
        let Some(parent) = metadata[path.to_string_lossy().as_ref()]["parent"].as_str() else {
            continue;
        };
        let parent = Path::new(parent);
        if let Some(parent_id) = by_path.get(parent).filter(|_| parent != path) {
            parents.insert(*id, *parent_id);
        }
    }
    let db = Ledger::open_database(&db_path)?;
    db.query("BEGIN IMMEDIATE", &[])?;
    let update = (|| {
        match db.query("PRAGMA user_version",&[])?.as_slice(){
            [0] if db.query("SELECT count(*) FROM sqlite_master WHERE type='table'",&[])?==[0]=>{
                db.query("CREATE TABLE project_relations(workspace INTEGER NOT NULL,project INTEGER NOT NULL,parent INTEGER NOT NULL,PRIMARY KEY(workspace,project))",&[])?;
                db.query("PRAGMA user_version=1",&[])?;
            }
            [1] if db.query("SELECT count(*) FROM pragma_table_info('project_relations') WHERE name IN ('workspace','project','parent')",&[])?==[3]=>(),
            _=>return Err(io::Error::other("Unsupported relation index schema")),
        }
        let scope = project_id(&root);
        let prior = db.query_all(
            "SELECT project,parent FROM project_relations WHERE workspace=?1",
            &[scope],
        )?;
        let mut pending = parents;
        for row in prior {
            let [child, old] = row[..] else {
                return Err(io::Error::other("Invalid relation row"));
            };
            match pending.get(&child) {
                None => {
                    db.query(
                        "DELETE FROM project_relations WHERE workspace=?1 AND project=?2",
                        &[scope, child],
                    )?;
                }
                Some(parent) if *parent == old => {
                    pending.remove(&child);
                }
                _ => (),
            }
        }
        for (child, parent) in pending {
            db.query("INSERT OR REPLACE INTO project_relations(workspace,project,parent) VALUES(?1,?2,?3)",&[scope,child,parent])?;
        }
        let aggregated = db
            .query_all(
                "SELECT parent,count(*) FROM project_relations WHERE workspace=?1 GROUP BY parent",
                &[scope],
            )?
            .into_iter()
            .filter_map(|row| match row.as_slice() {
                [id, n] => Some((*id, *n)),
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();
        let result = paths
            .into_iter()
            .map(|(id, path)| {
                (
                    path,
                    aggregated.get(&id).copied().unwrap_or(0).max(0) as usize,
                )
            })
            .collect();
        Ok::<_, io::Error>(result)
    })();
    match update {
        Ok(v) => {
            db.query("COMMIT", &[])?;
            Ok(v)
        }
        Err(e) => {
            let _ = db.query("ROLLBACK", &[]);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn json_rebuild_removes_old_links() {
        let base = std::env::temp_dir().join(format!(
            "kw-relations-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = base.join("settings");
        let root = base.join("workspace");
        let child = root.join("child");
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&child).unwrap();
        let root = root.canonicalize().unwrap();
        let child = child.canonicalize().unwrap();
        let items = vec![
            Project {
                path: root.clone(),
                stack: String::new(),
                group: String::new(),
            },
            Project {
                path: child.clone(),
                stack: String::new(),
                group: String::new(),
            },
        ];
        let linked = serde_json::json!({child.to_str().unwrap():{"parent":root.to_str().unwrap()}});
        assert_eq!(counts(&settings, &root, &items, &linked).unwrap()[&root], 1);
        assert_eq!(
            counts(&settings, &root, &items, &serde_json::json!({})).unwrap()[&root],
            0
        );
        let other = base.join("other");
        let other_child = other.join("child");
        fs::create_dir_all(&other_child).unwrap();
        let other = other.canonicalize().unwrap();
        let other_child = other_child.canonicalize().unwrap();
        let other_items = vec![
            Project {
                path: other.clone(),
                stack: String::new(),
                group: String::new(),
            },
            Project {
                path: other_child.clone(),
                stack: String::new(),
                group: String::new(),
            },
        ];
        let other_link =
            serde_json::json!({other_child.to_str().unwrap():{"parent":other.to_str().unwrap()}});
        assert_eq!(
            counts(&settings, &other, &other_items, &other_link).unwrap()[&other],
            1
        );
        assert_eq!(counts(&settings, &root, &items, &linked).unwrap()[&root], 1);
        assert_eq!(direct_counts(&root, &items, &linked)[&root], 1);
        let db = Ledger::open_database(
            &settings
                .canonicalize()
                .unwrap()
                .join("project-relations.sqlite"),
        )
        .unwrap();
        assert!(counts(&settings, &root, &items, &serde_json::Value::Null).is_err());
        assert_eq!(
            db.query(
                "SELECT count(*) FROM project_relations WHERE workspace=?",
                &[project_id(&root)]
            )
            .unwrap(),
            [1]
        );
        db.query("PRAGMA user_version=2", &[]).unwrap();
        drop(db);
        assert!(counts(&settings, &root, &items, &linked).is_err());
        fs::remove_dir_all(base).unwrap();
    }
}
