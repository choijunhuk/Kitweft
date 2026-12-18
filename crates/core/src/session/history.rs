//! Numeric return history. The portable summary is the only source of resumable identifiers.
use super::{ReturnSnapshot, read_snapshot};
use crate::usage::{Ledger, project_id};
use std::{fs, io, path::Path, time::UNIX_EPOCH};

#[derive(Debug, Eq, PartialEq)]
pub struct Entry {
    pub utc: String,
    pub counts: [Option<u8>; 5],
}

fn database(file: &Path) -> io::Result<std::path::PathBuf> {
    let dir = file
        .parent()
        .ok_or_else(|| io::Error::other("Missing return directory"))?;
    if dir.is_symlink() || file.extension().is_none_or(|ext| ext != "json") {
        return Err(io::Error::other("Invalid return history path"));
    }
    Ok(dir.canonicalize()?.join("history.sqlite"))
}
fn open(file: &Path) -> io::Result<Ledger> {
    let db = Ledger::open_database(&database(file)?)?;
    db.query("BEGIN IMMEDIATE", &[])?;
    match db.query("PRAGMA user_version", &[])?.as_slice() {
        [0] => {
            db.query("CREATE TABLE returns (id INTEGER PRIMARY KEY, project INTEGER NOT NULL, stamp INTEGER NOT NULL, tabs INTEGER NOT NULL, services INTEGER NOT NULL, terminals INTEGER NOT NULL, agents INTEGER NOT NULL, tools INTEGER NOT NULL)",&[])?;
            db.query("CREATE INDEX returns_project ON returns(project,id)", &[])?;
            db.query("PRAGMA user_version=1", &[])?;
        }
        [1] => (),
        _ => return Err(io::Error::other("Unsupported return history schema")),
    }
    Ok(db)
}
fn counts(s: &ReturnSnapshot) -> [i64; 5] {
    [
        s.editor_tabs,
        s.services,
        s.terminals,
        s.ai_sessions,
        s.external_tools,
    ]
    .map(|v| v.map_or(-1, i64::from))
}

fn insert(db: &Ledger, project: i64, s: &ReturnSnapshot, stamp: i64) -> io::Result<()> {
    let [tabs, services, terminals, agents, tools] = counts(s);
    db.query(
        "INSERT INTO returns(project,stamp,tabs,services,terminals,agents,tools) VALUES(?,?,?,?,?,?,?)",
        &[project,stamp,tabs,services,terminals,agents,tools],
    )?;
    Ok(())
}
pub(super) fn save(
    file: &Path,
    root: &Path,
    snapshot: &ReturnSnapshot,
    publish: impl FnOnce() -> io::Result<()>,
) -> io::Result<Option<String>> {
    let lock_path = file.with_extension("lock");
    if lock_path.is_symlink() {
        return Err(io::Error::other("Invalid summary lock"));
    }
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    // The first save can also create and commit the SQLite history schema.
    let _guard = crate::lock_with_timeout(lock, std::time::Duration::from_secs(3))?;
    let prior = if file.try_exists()? {
        Some(read_snapshot(file, root)?)
    } else {
        None
    };
    let staged = stage(file, root, snapshot, prior);
    publish()?;
    // A disabled or unavailable history must not prevent an explicit workspace save.
    Ok(staged
        .and_then(|db| db.query("COMMIT", &[]))
        .err()
        .map(|e| e.to_string()))
}
fn stage(
    file: &Path,
    root: &Path,
    snapshot: &ReturnSnapshot,
    prior: Option<ReturnSnapshot>,
) -> io::Result<Ledger> {
    let db = open(file)?;
    let project = project_id(root);
    if let Some(prior) = prior {
        // Import an older summary or a restored backup before publishing its replacement.
        let latest=db.query(
            "SELECT tabs,services,terminals,agents,tools FROM returns WHERE project=? ORDER BY id DESC LIMIT 1",
            &[project],
        )?;
        if latest != counts(&prior) {
            let modified = file
                .metadata()?
                .modified()?
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?;
            insert(&db, project, &prior, modified.as_secs() as i64)?;
        }
    }
    insert(&db, project, snapshot, db.now_seconds()?)?;
    db.query("DELETE FROM returns WHERE project=? AND id NOT IN (SELECT id FROM returns WHERE project=? ORDER BY id DESC LIMIT 100)",&[project,project])?;
    Ok(db)
}

pub fn recent(file: &Path, root: &Path) -> io::Result<Vec<Entry>> {
    let path = match database(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result?,
    };
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    if !path.symlink_metadata()?.is_file() || file.parent().is_none_or(|p| p.is_symlink()) {
        return Err(io::Error::other("Invalid return history path"));
    }
    let db = Ledger::open_database(&path)?;
    if db.query("PRAGMA user_version", &[])? != [1] {
        return Err(io::Error::other("Unsupported return history schema"));
    }
    let project = project_id(&root.canonicalize()?);
    let rows=db.query_all(
        "SELECT strftime('%Y%m%d',stamp,'unixepoch'),strftime('%H%M%S',stamp,'unixepoch'),
         tabs,services,terminals,agents,tools FROM returns WHERE project=? ORDER BY id DESC LIMIT 10",
        &[project],
    )?;
    rows.into_iter()
        .map(|row| {
            let [date, time, tabs, services, terminals, agents, tools] = row[..] else {
                return Err(io::Error::other("Invalid return history row"));
            };
            let values = [tabs, services, terminals, agents, tools];
            if date < 19700101 || values.iter().any(|n| !(-1..=255).contains(n)) {
                return Err(io::Error::other("Invalid return history values"));
            }
            Ok(Entry {
                utc: format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
                    date / 10000,
                    date / 100 % 100,
                    date % 100,
                    time / 10000,
                    time / 100 % 100,
                    time % 100
                ),
                counts: values.map(|n| u8::try_from(n).ok()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::remember_return;
    use std::{fs, path::PathBuf};
    fn setup(case: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kw-return-history-{case}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        dir
    }
    #[test]
    fn legacy_import_keeps_unknown_counts_and_omits_private_identifiers() {
        let dir = setup("old");
        let file = dir.join("project.json");
        assert!(recent(&file, &dir).unwrap().is_empty());
        let legacy = serde_json::json!({"version":1,"project":project_id(&dir),"editor_tabs":0,"services":3,"ai_sessions":1,"codex_session":"PRIVATE_THREAD_1"});
        fs::write(&file, legacy.to_string()).unwrap();
        let snapshot = ReturnSnapshot {
            editor_tabs: Some(2),
            terminals: Some(0),
            codex_session: Some("PRIVATE_THREAD_2".into()),
            ai_sessions: Some(1),
            ..Default::default()
        };
        remember_return(&file, &dir, &snapshot).unwrap();
        let rows = recent(&file, &dir).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].counts, [Some(0), Some(3), None, Some(1), None]);
        assert_eq!(rows[0].counts, [Some(2), None, Some(0), Some(1), None]);
        let path = database(&file).unwrap();
        assert!(!String::from_utf8_lossy(&fs::read(&path).unwrap()).contains("PRIVATE_THREAD"));
        let other = dir.join("other");
        fs::create_dir(&other).unwrap();
        assert!(recent(&file, &other).unwrap().is_empty());
        assert!(remember_return(&file, &other, &snapshot).is_err());
        fs::write(&file, legacy.to_string()).unwrap();
        remember_return(&file, &dir, &snapshot).unwrap();
        let rows = recent(&file, &dir).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].counts, [Some(0), Some(3), None, Some(1), None]);
        let before = fs::read(&file).unwrap();
        assert!(
            save(&file, &dir, &snapshot, || Err(io::Error::other(
                "injected failure"
            )))
            .is_err()
        );
        assert_eq!(rows, recent(&file, &dir).unwrap());
        Ledger::open_database(&path)
            .unwrap()
            .query("PRAGMA user_version=2", &[])
            .unwrap();
        assert_eq!(before, fs::read(&file).unwrap());
        let next = ReturnSnapshot::default();
        assert!(remember_return(&file, &dir, &next).unwrap().is_some());
        assert_eq!(read_snapshot(&file, &dir).unwrap(), next);
        assert_eq!(
            Ledger::open_database(&path)
                .unwrap()
                .query("PRAGMA user_version", &[])
                .unwrap(),
            [2]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn simultaneous_bookmarks_do_not_share_a_temporary_file() {
        let dir = setup("bookmark");
        let root = dir.canonicalize().unwrap();
        let file = root.join("bookmark.json");
        let barrier = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    barrier.wait();
                    super::super::bookmark(&file, &root, None).unwrap();
                });
            }
        });
        assert_eq!(super::super::restore(&file), Some((root, None)));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_waits_for_a_slow_history_writer() {
        let dir = setup("slow");
        let file = dir.join("return.json");
        let lock = fs::File::create(file.with_extension("lock")).unwrap();
        lock.lock().unwrap();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| remember_return(&file, &dir, &ReturnSnapshot::default()));
            std::thread::sleep(std::time::Duration::from_millis(500));
            assert!(!file.exists());
            drop(lock);
            assert!(writer.join().unwrap().unwrap().is_none());
        });
        assert_eq!(recent(&file, &dir).unwrap().len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_saves_match_the_last_published_file_and_keep_bounded_history() {
        let dir = setup("race");
        let file = dir.join("return.json");
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for n in [2, 3] {
                let (barrier, file, dir) = (&barrier, &file, &dir);
                scope.spawn(move || {
                    barrier.wait();
                    remember_return(
                        file,
                        dir,
                        &ReturnSnapshot {
                            terminals: Some(n),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                });
            }
        });
        let rows = recent(&file, &dir).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0].counts[2],
            read_snapshot(&file, &dir).unwrap().terminals
        );
        let db = open(&file).unwrap();
        for n in 0..105 {
            insert(&db, project_id(&dir), &ReturnSnapshot::default(), n).unwrap();
        }
        db.query("COMMIT", &[]).unwrap();
        remember_return(&file, &dir, &ReturnSnapshot::default()).unwrap();
        assert_eq!(recent(&file, &dir).unwrap().len(), 10);
        assert_eq!(
            db.query("SELECT count(*) FROM returns", &[]).unwrap(),
            [100]
        );
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }
}
