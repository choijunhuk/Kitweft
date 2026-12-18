//! Private, additive history transfer. Budgets and execution state are excluded.
use crate::usage::{self, Ledger};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

const MAX_ROWS: usize = 100_000;
const MAX_BYTES: u64 = 8 * 1024 * 1024;
#[derive(Clone)]
pub struct Review {
    pub incremental: bool,
    pub can_be_base: bool,
    pub usage: usize,
    pub decisions: usize,
    pub runs: usize,
    pub tests: usize,
    pub events: usize,
    pub archive: PathBuf,
    pub project: i64,
    bytes: Vec<u8>,
}
fn invalid() -> io::Error {
    io::Error::other("Invalid private history archive")
}
// The first two kind numbers are part of the v1 lineage database. Parents precede children.
const TABLES: [(usize, &str, &str, &str); 5] = [
    (
        2,
        "runs",
        "agent_runs",
        "source,stamp,COALESCE(outcome,-1),COALESCE(has_diff,0)",
    ),
    (
        0,
        "usage",
        "usage",
        "source,CAST(strftime('%s',stamp) AS INTEGER),COALESCE(tokens,-1),COALESCE(cost,-1),COALESCE(run_id,0),cost_partial",
    ),
    (
        1,
        "decisions",
        "decisions",
        "stamp,u.kind,decision,queued,COALESCE(run_id,0)",
    ),
    (3, "tests", "snapshot_tests", "stamp,outcome,width,a,b,c,d"),
    (
        4,
        "events",
        "flow_events",
        "stamp,COALESCE(flow,0),step,attempt,event,COALESCE(code,-9223372036854775808),recovered",
    ),
];

fn numbers(row: &Value) -> io::Result<Vec<i64>> {
    row.as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|n| n.as_i64().ok_or_else(invalid))
        .collect()
}

fn valid(kind: usize, data: &[i64]) -> bool {
    let stamp = |n: i64| (0..=253402300799).contains(&n);
    match (kind, data) {
        (
            0,
            [
                1..=7,
                time,
                -1..=1_000_000_000,
                -1..=100_000_000_000_000,
                0..=i64::MAX,
                partial @ 0..=1,
            ],
        ) => stamp(*time) && (*partial == 0 || data[3] >= 0),
        (1, [time, 1..=3, 0..=3, 0..=1, 0..=i64::MAX]) => stamp(*time),
        (2, [1..=7, time, -1..=4, 0..=1]) => stamp(*time),
        (3, [time, 0..=3, 64, _, _, _, _]) | (3, [time, 0..=3, 40, _, _, 0..=4294967295, 0]) => {
            stamp(*time)
        }
        (4, [time, 0, 0, 0, 0, i64::MIN, 0]) => stamp(*time),
        (
            4,
            [
                time,
                1..=i64::MAX,
                1..=64,
                1..=i64::MAX,
                1..=15,
                code,
                0..=1,
            ],
        ) => stamp(*time) && (*code == i64::MIN || i32::try_from(*code).is_ok()),
        _ => false,
    }
}

fn archive(path: &Path, project: i64) -> io::Result<(Vec<u8>, Value)> {
    if !path.is_absolute()
        || path.is_symlink()
        || !path.is_file()
        || path.metadata()?.len() > MAX_BYTES
    {
        return Err(invalid());
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let value = validate(&bytes, project)?;
    Ok((bytes, value))
}
fn validate(bytes: &[u8], project: i64) -> io::Result<Value> {
    let mut value: Value = serde_json::from_slice(bytes)?;
    let legacy = value["schema"] == 1;
    let has_partial = value["schema"] == 3;
    if value
        .get("incremental")
        .is_some_and(|v| !v.is_boolean() || legacy)
        || (!legacy && value["schema"] != 2 && value["schema"] != 3)
        || value["project"] != project
        || value["origin"].as_i64().is_none_or(|id| id <= 0)
    {
        return Err(invalid());
    }
    let mut parents = HashMap::new();
    for (kind, name, _, _) in TABLES {
        if legacy && kind > 1 {
            value[name] = json!([]);
        }
        let rows = value[name].as_array_mut().ok_or_else(invalid)?;
        if rows.len() > MAX_ROWS {
            return Err(invalid());
        }
        let mut seen = HashSet::new();
        for row in rows {
            if legacy {
                let a = row.as_array_mut().ok_or_else(invalid)?;
                if a.len() != 6 {
                    return Err(invalid());
                }
                a.push(json!(0));
            }
            if kind == 0 && !has_partial {
                row.as_array_mut().ok_or_else(invalid)?.push(json!(0));
            }
            let n = numbers(row)?;
            if n.len() < 3
                || n[0] <= 0
                || n[1] <= 0
                || !seen.insert((n[0], n[1]))
                || !valid(kind, &n[2..])
            {
                return Err(invalid());
            }
            match kind {
                2 => {
                    parents.insert((kind, n[0], n[1]), n[2]);
                }
                4 if n[3] == 0 => {
                    parents.insert((kind, n[0], n[1]), 0);
                }
                4 if !parents.contains_key(&(kind, n[0], n[3])) => return Err(invalid()),
                0 | 1
                    if n[6] != 0
                        && parents.get(&(2, n[0], n[6]))
                            != Some(&if kind == 0 { n[2] } else { 1 }) =>
                {
                    return Err(invalid());
                }
                _ => {}
            }
        }
    }
    Ok(value)
}
fn origin(db: &Ledger) -> io::Result<i64> {
    db.query(
        "CREATE TABLE IF NOT EXISTS history_origin(id INTEGER PRIMARY KEY)",
        &[],
    )?;
    db.query("INSERT INTO history_origin(id) SELECT ((random() & 9223372036854775807) % 9223372036854775806)+1 WHERE NOT EXISTS(SELECT 1 FROM history_origin)",&[])?;
    db.query("SELECT id FROM history_origin LIMIT 1", &[])?
        .first()
        .copied()
        .ok_or_else(invalid)
}
pub fn export(db_path: &Path, root: &Path, target: &Path) -> io::Result<Review> {
    export_since(db_path, root, target, None)
}

fn retain_delta(snapshot: &mut Value, base: &Value) -> io::Result<()> {
    if base["origin"] != snapshot["origin"]
        || base["incremental"] == true
        || !matches!(base["schema"].as_u64(), Some(2 | 3))
    {
        return Err(io::Error::other(
            "Choose a full version 2 backup from this database",
        ));
    }
    let mut keep = HashSet::new();
    for (kind, name, _, _) in TABLES {
        let old = base[name]
            .as_array()
            .ok_or_else(invalid)?
            .iter()
            .map(|row| ((row[0].as_i64(), row[1].as_i64()), row))
            .collect::<HashMap<_, _>>();
        for row in snapshot[name].as_array().ok_or_else(invalid)? {
            let owner = row[0].as_i64().ok_or_else(invalid)?;
            let id = row[1].as_i64().ok_or_else(invalid)?;
            if old.get(&(Some(owner), Some(id))).copied() == Some(row) {
                continue;
            }
            keep.insert((kind, owner, id));
            if let Some((parent, index)) = link(kind)
                && let Some(key) = row[index].as_i64().filter(|v| *v > 0)
            {
                keep.insert((parent, owner, key));
            }
        }
    }
    for (kind, name, _, _) in TABLES {
        snapshot[name]
            .as_array_mut()
            .ok_or_else(invalid)?
            .retain(|row| {
                keep.contains(&(kind, row[0].as_i64().unwrap(), row[1].as_i64().unwrap()))
            });
    }
    snapshot["incremental"] = json!(true);
    Ok(())
}

pub fn export_since(
    db_path: &Path,
    root: &Path,
    target: &Path,
    base: Option<&Review>,
) -> io::Result<Review> {
    let project = usage::project_id(&root.canonicalize()?);
    if !target.is_absolute()
        || target.exists()
        || target
            .parent()
            .is_none_or(|p| !p.is_dir() || p.is_symlink())
    {
        return Err(invalid());
    }
    let baseline = base
        .map(|view| -> io::Result<Value> {
            let (raw, data) = archive(&view.archive, project)?;
            if raw != view.bytes {
                return Err(io::Error::other("Base history changed since review"));
            }
            Ok(data)
        })
        .transpose()?;
    let db = Ledger::open(db_path)?;
    let origin = origin(&db)?;
    db.query("BEGIN", &[])?;
    let result = (|| {
        let mut snapshot = json!({"schema":3,"project":project,"origin":origin});
        let mut links = HashMap::new();
        for (kind, name, table, columns) in TABLES {
            let sql = format!(
                "SELECT u.rowid,COALESCE(l.origin,?2),COALESCE(l.source_row,u.rowid),{columns} FROM {table} u LEFT JOIN history_lineage l ON l.project=u.project AND l.local_row=u.rowid AND l.kind={kind} WHERE u.project=?1 ORDER BY u.rowid LIMIT 100001"
            );
            let mut rows = db.query_all(&sql, &[project, origin])?;
            if rows.len() > MAX_ROWS {
                return Err(invalid());
            }
            for row in &mut rows {
                let local = row.remove(0);
                if kind == 2 || (kind == 4 && row[3] == 0) {
                    links.insert((kind, local), (row[0], row[1]));
                }
                if let Some((parent, index)) = link(kind)
                    && row[index] != 0
                {
                    let &(owner, source) = links.get(&(parent, row[index])).ok_or_else(invalid)?;
                    if owner != row[0] {
                        return Err(invalid());
                    }
                    row[index] = source;
                }
            }
            snapshot[name] = json!(rows);
        }
        if let Some(base) = baseline.as_ref() {
            retain_delta(&mut snapshot, base)?;
        }
        serde_json::to_vec(&snapshot).map_err(io::Error::other)
    })();
    db.query("COMMIT", &[])?;
    let bytes = result?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let value = validate(&bytes, project)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(target)?;
    use std::io::Write;
    if let Err(error) = file.write_all(&bytes).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(target);
        return Err(error);
    }
    Ok(summary(target, project, bytes, &value))
}
pub fn review(path: &Path, root: &Path) -> io::Result<Review> {
    let project = usage::project_id(&root.canonicalize()?);
    let (bytes, value) = archive(path, project)?;
    Ok(summary(path, project, bytes, &value))
}
fn summary(path: &Path, project: i64, bytes: Vec<u8>, value: &Value) -> Review {
    Review {
        incremental: value["incremental"] == true,
        can_be_base: matches!(value["schema"].as_u64(), Some(2 | 3))
            && value["incremental"] != true,
        usage: value["usage"].as_array().unwrap().len(),
        decisions: value["decisions"].as_array().unwrap().len(),
        runs: value["runs"].as_array().unwrap().len(),
        tests: value["tests"].as_array().unwrap().len(),
        events: value["events"].as_array().unwrap().len(),
        archive: path.to_owned(),
        project,
        bytes,
    }
}
fn link(kind: usize) -> Option<(usize, usize)> {
    match kind {
        0 | 1 => Some((2, 6)),
        4 => Some((4, 3)),
        _ => None,
    }
}
const INSERTS: [&str; 5] = [
    "INSERT INTO usage(project,source,stamp,tokens,cost,run_id,cost_partial) VALUES(?1,?2,datetime(?3,'unixepoch'),NULLIF(?4,-1),NULLIF(?5,-1),NULLIF(?6,0),?7)",
    "INSERT INTO decisions(project,stamp,kind,decision,queued,run_id) VALUES(?1,?2,?3,?4,?5,NULLIF(?6,0))",
    "INSERT INTO agent_runs(project,source,stamp,outcome,has_diff) VALUES(?1,?2,?3,?4,?5)",
    "INSERT INTO snapshot_tests(project,stamp,outcome,width,a,b,c,d) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
    "INSERT INTO flow_events(project,stamp,flow,step,attempt,event,code,recovered) VALUES(?1,?2,NULLIF(?3,0),?4,?5,?6,NULLIF(?7,-9223372036854775808),?8)",
];
pub fn restore(db_path: &Path, root: &Path, expected: &Review) -> io::Result<[usize; 5]> {
    let project = usage::project_id(&root.canonicalize()?);
    if project != expected.project {
        return Err(invalid());
    }
    let (bytes, value) = archive(&expected.archive, project)?;
    if bytes != expected.bytes {
        return Err(io::Error::other("History changed since review"));
    }
    let db = Ledger::open(db_path)?;
    db.query("BEGIN IMMEDIATE", &[])?;
    let result = (|| {
        let local_origin = origin(&db)?;
        db.query("CREATE TABLE IF NOT EXISTS history_imports(project INTEGER NOT NULL, archive INTEGER NOT NULL, row INTEGER NOT NULL, kind INTEGER NOT NULL, PRIMARY KEY(project,archive,row,kind))",&[])?;

        let mut added = [0; 5];
        let mut links = HashMap::new();
        for (kind, name, table, columns) in TABLES {
            let select = format!("SELECT {columns} FROM {table} u WHERE project=?1 AND rowid=?2");
            for row in value[name].as_array().unwrap() {
                let mut n = numbers(row)?;
                let (owner, source) = (n[0], n[1]);
                if let Some((parent, index)) = link(kind)
                    && n[index] != 0
                {
                    n[index] = *links.get(&(parent, owner, n[index])).ok_or_else(invalid)?;
                }
                let key = [project, owner, source, kind as i64];
                let existing = if owner == local_origin {
                    if !db.query("SELECT 1 FROM history_lineage WHERE project=?1 AND local_row=?2 AND kind=?3",&[project,source,kind as i64])?.is_empty(){return Err(invalid());}
                    Some(source)
                } else {
                    db.query("SELECT local_row FROM history_lineage WHERE project=?1 AND origin=?2 AND source_row=?3 AND kind=?4",&key)?.first().copied()
                };
                let id = if let Some(id) = existing {
                    let mut stored = db.query(&select, &[project, id])?;
                    if kind == 0 && stored.len() == 6 {
                        if value["schema"] != 3 {
                            // An older file says nothing about completeness.
                            n[7] = stored[5];
                        } else if owner != local_origin
                            && stored[5] == 0
                            && n[7] == 1
                            && stored[..4] == n[2..6]
                            && (stored[4] == 0 || stored[4] == n[6])
                        {
                            db.query(
                                "UPDATE usage SET cost_partial=1 WHERE project=?1 AND id=?2",
                                &[project, id],
                            )?;
                            stored[5] = 1;
                        }
                    }
                    if stored != n[2..] {
                        if kind == 2
                            && stored.len() == 4
                            && stored[0] == n[2]
                            && n[4] == -1
                            && stored[2] >= 0
                        {
                            // An older unconfirmed observation cannot undo a final result.
                        } else if kind == 2
                            && owner != local_origin
                            && stored.len() == 4
                            && stored[0] == n[2]
                            && stored[2] == -1
                            && n[4] >= 0
                            && n[3] >= stored[1]
                        {
                            db.query("UPDATE agent_runs SET stamp=?3,outcome=?4,has_diff=?5 WHERE project=?1 AND id=?2 AND outcome=-1",&[project,id,n[3],n[4],n[5]])?;
                        } else if kind <= 1
                            && owner != local_origin
                            && stored.len() == if kind == 0 { 6 } else { 5 }
                            && stored[..4] == n[2..6]
                            && stored[4] == 0
                            && n[6] > 0
                            && (kind != 0 || stored[5] == n[7])
                        {
                            // A legacy archive did not have a run link. Never relink a local row.
                            db.query(&format!("UPDATE {table} SET run_id=?3 WHERE project=?1 AND rowid=?2 AND run_id IS NULL"),&[project,id,n[6]])?;
                        } else if !(value["schema"] == 1
                            && stored.len() == if kind == 0 { 6 } else { 5 }
                            && stored[..4] == n[2..6])
                        {
                            return Err(io::Error::other(
                                "History record conflicts with existing origin",
                            ));
                        }
                    }
                    id
                } else {
                    db.query(
                        "INSERT INTO history_imports(project,archive,row,kind) VALUES(?1,?2,?3,?4)",
                        &key,
                    )?;
                    n[1] = project;
                    db.query(INSERTS[kind], &n[1..])?;
                    let id = db.query("SELECT last_insert_rowid()", &[])?[0];
                    db.query("INSERT INTO history_lineage(project,local_row,kind,origin,source_row) VALUES(?1,?2,?3,?4,?5)",&[project,id,kind as i64,owner,source])?;
                    added[kind] += 1;
                    id
                };
                if kind == 2 || (kind == 4 && n[3] == 0) {
                    links.insert((kind, owner, source), id);
                }
            }
        }
        Ok(added)
    })();
    match result {
        Ok(counts) => {
            db.query("COMMIT", &[])?;
            Ok(counts)
        }
        Err(error) => {
            let _ = db.query("ROLLBACK", &[]);
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn antigravity_history_preserves_run_identity_and_unknown_cost() {
        let root = std::env::temp_dir().join(format!("kw-agy-history-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let project = usage::project_id(&root);
        let source = root.join("source.db");
        let target = root.join("target.db");
        let provider = usage::Source::Antigravity;
        let db = Ledger::open(&source).unwrap();
        let run = db.start_run(project, provider).unwrap();
        db.finish_run(
            project,
            run,
            provider,
            "completed",
            false,
            (Some(7), None, false),
        )
        .unwrap();
        drop(db);
        let snapshot = export(&source, &root, &root.join("usage.json")).unwrap();
        assert_eq!(restore(&target, &root, &snapshot).unwrap()[0], 1);
        assert_eq!(restore(&target, &root, &snapshot).unwrap(), [0; 5]);
        let db = Ledger::open(&target).unwrap();
        assert_eq!(db.query("SELECT u.source, r.source, u.tokens, u.cost IS NULL FROM usage u JOIN agent_runs r ON r.id=u.run_id", &[]).unwrap(), [7, 7, 7, 1]);
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_source_never_creates_an_unusable_export() {
        let dir = std::env::temp_dir().join(format!("kw-invalid-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let src = root.join("source.db");
        let project = usage::project_id(&root);
        let target = root.join("backup.json");
        let db = Ledger::open(&src).unwrap();
        db.query(
            "INSERT INTO usage(project,source,tokens) VALUES(?1,1,2000000000)",
            &[project],
        )
        .unwrap();
        assert!(export(&src, &root, &target).is_err());
        assert!(!target.exists());
        db.query("UPDATE usage SET tokens=5", &[]).unwrap();
        assert_eq!(export(&src, &root, &target).unwrap().usage, 1);
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn late_conflict_rolls_back_all_earlier_rows_and_lineage() {
        let dir = std::env::temp_dir().join(format!("kw-history-conflict-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let project = usage::project_id(&root);
        let src = root.join("from.db");
        let dst = root.join("to.db");
        let db = Ledger::open(&src).unwrap();
        db.query(
            "INSERT INTO flow_events(project,step,attempt,event) VALUES(?1,0,0,0)",
            &[project],
        )
        .unwrap();
        let first = export(&src, &root, &root.join("first.json")).unwrap();
        restore(&dst, &root, &first).unwrap();
        let id = db.start_codex(project).unwrap();
        db.finish_codex(project, id, "completed", false, Some(4))
            .unwrap();
        db.record_test(project, &"0".repeat(40), Some(0), false, true)
            .unwrap();
        let next = export(&src, &root, &root.join("next.json")).unwrap();
        let mut conflict: Value = serde_json::from_slice(&next.bytes).unwrap();
        conflict["events"][0][2] = json!(1);
        let path = root.join("conflict.json");
        fs::write(&path, conflict.to_string()).unwrap();
        assert!(restore(&dst, &root, &review(&path, &root).unwrap()).is_err());
        let target = Ledger::open(&dst).unwrap();
        assert_eq!(target.timeline(project, None, 100).unwrap().len(), 1);
        assert_eq!(
            target
                .query("SELECT count(*) FROM history_imports", &[])
                .unwrap(),
            [1]
        );
        assert_eq!(
            target
                .query("SELECT count(*) FROM history_lineage", &[])
                .unwrap(),
            [1]
        );
        assert_eq!(restore(&dst, &root, &next).unwrap(), [1, 0, 1, 1, 0]);
        drop(target);
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn incremental_export_includes_only_changes_and_required_ancestors() {
        let root = std::env::temp_dir().join(format!("kw-delta-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let project = usage::project_id(&root);
        let src = root.join("src.db");
        let dst = root.join("dst.db");
        let db = Ledger::open(&src).unwrap();
        let run = db.start_codex(project).unwrap();
        db.record(project, usage::Source::Gemini, Some(10), None)
            .unwrap();
        db.query(
            "INSERT INTO flow_events(project,step,attempt,event) VALUES(?1,0,0,0)",
            &[project],
        )
        .unwrap();
        let base = export(&src, &root, &root.join("base.json")).unwrap();
        db.finish_codex(project, run, "completed", false, Some(5))
            .unwrap();
        db.query(
            "INSERT INTO flow_events(project,flow,step,attempt,event) VALUES(?1,1,1,1,5)",
            &[project],
        )
        .unwrap();
        let delta = export_since(&src, &root, &root.join("delta.json"), Some(&base)).unwrap();
        assert!(delta.incremental);
        assert_eq!((delta.usage, delta.runs, delta.events), (1, 1, 2));
        assert_eq!(restore(&dst, &root, &base).unwrap(), [1, 0, 1, 0, 1]);
        assert_eq!(restore(&dst, &root, &delta).unwrap(), [1, 0, 0, 0, 1]);
        assert_eq!(restore(&dst, &root, &delta).unwrap(), [0; 5]);
        assert_eq!(
            Ledger::open(&dst)
                .unwrap()
                .totals(Some(project), None, false)
                .unwrap()
                .tokens,
            15
        );
        let rejected = root.join("rejected.json");
        assert!(export_since(&src, &root, &rejected, Some(&delta)).is_err());
        assert!(export_since(&dst, &root, &rejected, Some(&base)).is_err());
        fs::write(&base.archive, b"{}").unwrap();
        assert!(export_since(&src, &root, &rejected, Some(&base)).is_err());
        assert!(!rejected.exists());
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remaps_runs_and_workflow_parents_on_overlapping_and_relayed_imports() {
        use crate::usage::{Decision, RequestKind, Source};
        let dir = std::env::temp_dir().join(format!("kw-history-links-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let project = usage::project_id(&root);
        let source = root.join("from.db");
        let target = root.join("to.db");
        let db = Ledger::open(&source).unwrap();
        let id = db.start_codex(project).unwrap();
        db.decision(
            project,
            RequestKind::Command,
            Decision::AcceptedOnce,
            true,
            Some(id),
        )
        .unwrap();
        db.query(
            "INSERT INTO flow_events(project,step,attempt,event) VALUES(?1,0,0,0)",
            &[project],
        )
        .unwrap();
        let first = export(&source, &root, &root.join("first.json")).unwrap();
        db.finish_codex(project, id, "completed", true, Some(21))
            .unwrap();
        db.query(
            "INSERT INTO flow_events(project,flow,step,attempt,event,code) VALUES(?1,1,1,2,6,0)",
            &[project],
        )
        .unwrap();
        let hash = "ff".repeat(32);
        db.record_test(project, &hash, Some(0), false, true)
            .unwrap();
        db.start_codex(project.wrapping_add(1)).unwrap();
        let last = export(&source, &root, &root.join("last.json")).unwrap();
        assert_eq!(
            (
                last.runs,
                last.usage,
                last.decisions,
                last.events,
                last.tests
            ),
            (1, 1, 1, 2, 1)
        );
        let dest = Ledger::open(&target).unwrap();
        dest.start_run(project, Source::Claude).unwrap();
        dest.query(
            "INSERT INTO flow_events(project,step,attempt,event) VALUES(?1,0,0,0)",
            &[project],
        )
        .unwrap();
        assert_eq!(restore(&target, &root, &first).unwrap(), [0, 1, 1, 0, 1]);
        assert!(
            dest.finish_codex(project, 2, "completed", false, Some(99))
                .is_err()
        );
        assert_eq!(restore(&target, &root, &last).unwrap(), [1, 0, 0, 1, 1]);
        assert_eq!(restore(&target, &root, &first).unwrap(), [0; 5]);
        let rows = dest.timeline(project, None, 30).unwrap();
        assert_eq!(rows.iter().filter(|e| e.imported).count(), 6);
        assert!(rows.iter().any(|e| e.id == "run:1" && !e.imported));
        assert!(rows.iter().any(|e| e.id == "test:1" && e.imported));
        assert_eq!(
            rows.iter()
                .filter(|e| e.summary.starts_with("run:2 ·"))
                .count(),
            2
        );
        assert!(
            rows.iter()
                .any(|e| e.id == "run:2" && e.summary == "completed · diff reported")
        );
        assert!(rows.iter().any(|e| e.summary.ends_with(&hash)));
        assert!(
            rows.iter()
                .any(|e| e.summary == "flow:2 · step 1 · attempt 2 · passed · exit 0")
        );
        let relay = export(&target, &root, &root.join("relay.json")).unwrap();
        let third = root.join("third.db");
        assert_eq!(restore(&third, &root, &relay).unwrap(), [1, 1, 2, 1, 3]);
        assert_eq!(restore(&third, &root, &last).unwrap(), [0; 5]);
        let original: Value = serde_json::from_slice(&last.bytes).unwrap();
        let mut legacy = original.clone();
        legacy["schema"] = json!(1);
        legacy["usage"][0].as_array_mut().unwrap().pop();
        for name in ["usage", "decisions"] {
            legacy[name][0].as_array_mut().unwrap().pop();
        }
        for name in ["runs", "tests", "events"] {
            legacy.as_object_mut().unwrap().remove(name);
        }
        let file = root.join("legacy.json");
        fs::write(&file, legacy.to_string()).unwrap();
        let legacy = review(&file, &root).unwrap();
        let upgrade = root.join("upgrade.db");
        assert_eq!(restore(&upgrade, &root, &legacy).unwrap(), [1, 1, 0, 0, 0]);
        assert_eq!(restore(&upgrade, &root, &last).unwrap(), [0, 0, 1, 1, 2]);
        assert_eq!(restore(&upgrade, &root, &legacy).unwrap(), [0; 5]);
        let rows = Ledger::open(&upgrade)
            .unwrap()
            .timeline(project, None, 30)
            .unwrap();
        assert_eq!(
            rows.iter()
                .filter(|e| e.summary.starts_with("run:1 ·"))
                .count(),
            2
        );
        for (name, index, column, bad) in [
            ("usage", 0, 6, 999),
            ("usage", 0, 2, 2),
            ("events", 1, 3, 999),
            ("events", 1, 6, 99),
            ("tests", 0, 4, 32),
        ] {
            let mut changed = original.clone();
            changed[name][index][column] = json!(bad);
            fs::write(&file, changed.to_string()).unwrap();
            assert!(review(&file, &root).is_err(), "{name} {column}");
        }
        drop(db);
        drop(dest);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn partial_cost_survives_export_import_and_legacy_reimport() {
        let root = std::env::temp_dir().join(format!("kw-partial-history-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let source = root.join("source.db");
        let project = usage::project_id(&root);
        let db = Ledger::open(&source).unwrap();
        let run = db.start_run(project, usage::Source::OpenCode).unwrap();
        db.finish_run(
            project,
            run,
            usage::Source::OpenCode,
            "completed",
            false,
            (Some(3), Some(0.125), true),
        )
        .unwrap();
        let archive = root.join("partial.json");
        let snapshot = export(&source, &root, &archive).unwrap();
        let raw: Value = serde_json::from_slice(&snapshot.bytes).unwrap();
        assert_eq!(raw["schema"], 3);
        assert_eq!(raw["usage"][0][7], 1);
        let invalid_file = root.join("invalid.json");
        let mut invalid = raw.clone();
        invalid["usage"][0][5] = json!(-1);
        fs::write(&invalid_file, invalid.to_string()).unwrap();
        assert!(review(&invalid_file, &root).is_err());
        let target = root.join("target.db");
        assert_eq!(restore(&target, &root, &snapshot).unwrap()[0], 1);
        let target_db = Ledger::open(&target).unwrap();
        assert_eq!(
            target_db
                .query("SELECT cost,cost_partial FROM usage", &[])
                .unwrap(),
            [125000, 1]
        );
        let mut old = raw;
        old["schema"] = json!(2);
        old["usage"][0].as_array_mut().unwrap().pop();
        let old_file = root.join("old.json");
        fs::write(&old_file, old.to_string()).unwrap();
        let old_review = review(&old_file, &root).unwrap();
        assert_eq!(restore(&target, &root, &old_review).unwrap(), [0; 5]);
        let mut unlinked: Value = serde_json::from_slice(&snapshot.bytes).unwrap();
        unlinked["usage"][0][6] = json!(0);
        let unlinked_file = root.join("unlinked.json");
        fs::write(&unlinked_file, unlinked.to_string()).unwrap();
        let relink = root.join("relink.db");
        restore(&relink, &root, &review(&unlinked_file, &root).unwrap()).unwrap();
        assert_eq!(restore(&relink, &root, &old_review).unwrap(), [0; 5]);
        assert_eq!(
            Ledger::open(&relink)
                .unwrap()
                .query("SELECT cost_partial,run_id IS NOT NULL FROM usage", &[])
                .unwrap(),
            [1, 1]
        );
        let mut legacy = old.clone();
        legacy["schema"] = json!(1);
        legacy["usage"][0].as_array_mut().unwrap().pop();
        legacy.as_object_mut().unwrap().remove("runs");
        let legacy_file = root.join("legacy.json");
        fs::write(&legacy_file, legacy.to_string()).unwrap();
        let legacy = review(&legacy_file, &root).unwrap();
        assert_eq!(restore(&target, &root, &legacy).unwrap(), [0; 5]);
        assert_eq!(
            target_db
                .query("SELECT cost,cost_partial FROM usage", &[])
                .unwrap(),
            [125000, 1]
        );
        let delta =
            export_since(&source, &root, &root.join("delta.json"), Some(&old_review)).unwrap();
        let delta_value: Value = serde_json::from_slice(&delta.bytes).unwrap();
        assert_eq!(delta_value["usage"][0][7], 1);
        let upgrade = root.join("upgrade.db");
        assert_eq!(restore(&upgrade, &root, &old_review).unwrap()[0], 1);
        assert_eq!(restore(&upgrade, &root, &delta).unwrap(), [0; 5]);
        assert_eq!(
            Ledger::open(&upgrade)
                .unwrap()
                .query(
                    "SELECT cost,cost_partial,run_id IS NOT NULL FROM usage",
                    &[]
                )
                .unwrap(),
            [125000, 1, 1]
        );
        assert_eq!(restore(&target, &root, &delta).unwrap(), [0; 5]);
        let mut conflict = delta_value;
        conflict["usage"][0][7] = json!(0);
        let conflict_file = root.join("conflict.json");
        fs::write(&conflict_file, conflict.to_string()).unwrap();
        assert!(restore(&target, &root, &review(&conflict_file, &root).unwrap()).is_err());
        drop(target_db);
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn snapshot_is_consistent_and_restore_preserves_duplicates_once() {
        let root = std::env::temp_dir().join(format!("kw-usage-history-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let project = usage::project_id(&root);
        let source = root.join("source.sqlite");
        let target = root.join("target.sqlite");
        let archive = root.join("history.json");
        let db = Ledger::open(&source).unwrap();
        for _ in 0..2 {
            db.query("INSERT INTO usage(project,source,stamp,tokens,cost) VALUES(?1,2,'2026-01-01 00:00:00',NULL,NULL)",&[project]).unwrap();
        }
        db.query(
            "INSERT INTO decisions(project,stamp,kind,decision,queued) VALUES(?1,1700000000,1,0,0)",
            &[project],
        )
        .unwrap();
        db.query("INSERT INTO budgets(id,daily,monthly) VALUES(1,1,2)", &[])
            .unwrap();
        drop(db);
        let view = export(&source, &root, &archive).unwrap();
        assert_eq!((view.usage, view.decisions), (2, 1));
        assert_eq!(restore(&target, &root, &view).unwrap(), [2, 1, 0, 0, 0]);
        assert_eq!(restore(&target, &root, &view).unwrap(), [0, 0, 0, 0, 0]);
        assert_eq!(restore(&source, &root, &view).unwrap(), [0, 0, 0, 0, 0]);
        let source_db = Ledger::open(&source).unwrap();
        source_db.query("INSERT INTO usage(project,source,stamp,tokens,cost) VALUES(?1,2,'2026-01-01 00:00:01',3,4)",&[project]).unwrap();
        drop(source_db);
        let newer = export(&source, &root, &root.join("newer.json")).unwrap();
        assert_eq!(restore(&target, &root, &newer).unwrap(), [1, 0, 0, 0, 0]);
        assert_eq!(restore(&target, &root, &newer).unwrap(), [0, 0, 0, 0, 0]);
        let relay = export(&target, &root, &root.join("relay.json")).unwrap();
        assert_eq!(restore(&source, &root, &relay).unwrap(), [0, 0, 0, 0, 0]);
        let third = root.join("third.sqlite");
        assert_eq!(restore(&third, &root, &relay).unwrap(), [3, 1, 0, 0, 0]);
        let back = export(&third, &root, &root.join("back.json")).unwrap();
        assert_eq!(restore(&source, &root, &back).unwrap(), [0, 0, 0, 0, 0]);
        let conflict_path = root.join("conflict.json");
        let mut conflict: Value = serde_json::from_slice(&fs::read(&archive).unwrap()).unwrap();
        conflict["usage"][0][4] = json!(999);
        fs::write(&conflict_path, serde_json::to_vec(&conflict).unwrap()).unwrap();
        let conflict = review(&conflict_path, &root).unwrap();
        assert!(restore(&target, &root, &conflict).is_err());
        let db = Ledger::open(&target).unwrap();
        assert_eq!(
            db.query("SELECT COUNT(*) FROM usage", &[]).unwrap(),
            vec![3]
        );
        assert_eq!(
            db.query("SELECT COUNT(*) FROM decisions", &[]).unwrap(),
            vec![1]
        );
        assert_eq!(
            db.query("SELECT COUNT(*) FROM budgets", &[]).unwrap(),
            vec![0]
        );
        assert_eq!(
            db.query(
                "SELECT COUNT(*) FROM usage WHERE tokens IS NULL AND cost IS NULL",
                &[]
            )
            .unwrap(),
            vec![2]
        );
        drop(db);
        fs::write(&archive, "{}").unwrap();
        assert!(restore(&target, &root, &view).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
