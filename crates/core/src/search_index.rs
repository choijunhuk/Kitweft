//! Opt-in SQLite candidate index. It stores integer hashes only and verifies matches from disk.
use crate::{
    document::Document,
    project::entries,
    search::{self, Matches},
    usage::Ledger,
};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
#[derive(Default, Debug)]
pub struct Update {
    pub indexed: usize,
    pub unchanged: usize,
    pub skipped: usize,
    pub limited: bool,
}
pub struct ResultSet {
    pub matches: Matches,
    pub stale_files: usize,
}
pub fn local_path(root: &Path) -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| io::Error::other("User home unavailable"))?;
    local_path_at(root, &PathBuf::from(home))
}
fn local_path_at(root: &Path, home: &Path) -> io::Result<PathBuf> {
    if !home.is_absolute() {
        return Err(io::Error::other("User home must be absolute"));
    }
    let base = home.join(".kitweft");
    let dir = base.join("search-index");
    for path in [&base, &dir] {
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(io::Error::other("Index settings path is a symlink"));
        }
        if !path.exists() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(path)?;
            }
            #[cfg(not(unix))]
            fs::create_dir(path)?;
        }
        if !path.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("Index directory is invalid"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if path == &dir && path.metadata()?.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::other("Index directory is not private"));
            }
        }
    }
    Ok(dir.join(format!(
        "{:016x}.sqlite",
        hash(root.canonicalize()?.as_os_str().as_encoded_bytes()) as u64
    )))
}
fn hash(bytes: &[u8]) -> i64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    }) as i64
}
fn path_id(root: &Path, path: &Path) -> i64 {
    hash(
        path.strip_prefix(root)
            .unwrap_or(path)
            .as_os_str()
            .as_encoded_bytes(),
    )
}
fn stamp(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos().min(i64::MAX as u128) as i64)
}
fn terms(text: &str) -> BTreeSet<i64> {
    let chars = text.chars().collect::<Vec<_>>();
    chars
        .windows(3)
        .take(10_000)
        .map(|part| hash(part.iter().collect::<String>().as_bytes()))
        .collect()
}
fn paths(root: &Path) -> io::Result<(Vec<PathBuf>, usize, bool)> {
    let root = root.canonicalize()?;
    let mut dirs = vec![root.clone()];
    let mut files = Vec::new();
    let mut skipped = 0;
    let mut limited = false;
    while let Some(dir) = dirs.pop() {
        let rows = match entries(&dir) {
            Ok(rows) => rows,
            Err(e) if dir == root => return Err(e),
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        for path in rows {
            if files.len() >= 2000 {
                limited = true;
                break;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with('.')
                || matches!(
                    name.as_ref(),
                    "vendor" | "build" | "dist" | "target" | "node_modules"
                )
            {
                continue;
            }
            let Ok(meta) = path.symlink_metadata() else {
                skipped += 1;
                continue;
            };
            if meta.is_dir() {
                dirs.push(path);
            } else if meta.is_file() && meta.len() <= 2 * 1024 * 1024 {
                files.push(path);
            } else {
                skipped += 1;
            }
        }
        if limited {
            break;
        }
    }
    Ok((files, skipped, limited))
}
fn open(database: &Path, root: &Path) -> io::Result<Ledger> {
    let parent = database
        .parent()
        .ok_or_else(|| io::Error::other("Index path has no parent"))?;
    if !parent.is_dir() || parent.symlink_metadata()?.file_type().is_symlink() {
        return Err(io::Error::other(
            "Choose an existing private index directory",
        ));
    }
    let name = database
        .file_name()
        .ok_or_else(|| io::Error::other("Index path has no filename"))?;
    let db = Ledger::open_database(&parent.canonicalize()?.join(name))?;
    db.query(
        "CREATE TABLE IF NOT EXISTS origin (id INTEGER PRIMARY KEY)",
        &[],
    )?;
    db.query("CREATE TABLE IF NOT EXISTS files (path INTEGER PRIMARY KEY, size INTEGER NOT NULL, modified INTEGER NOT NULL, generation INTEGER NOT NULL)", &[])?;
    db.query("CREATE TABLE IF NOT EXISTS terms (token INTEGER NOT NULL, path INTEGER NOT NULL, PRIMARY KEY(token,path))", &[])?;
    let id = hash(root.as_os_str().as_encoded_bytes());
    let origin = db.query("SELECT id FROM origin LIMIT 1", &[])?;
    if !origin.is_empty() && origin[0] != id {
        return Err(io::Error::other("Index belongs to another workspace"));
    }
    db.query("INSERT OR IGNORE INTO origin(id) VALUES(?)", &[id])?;
    Ok(db)
}
pub fn update(root: &Path, database: &Path) -> io::Result<Update> {
    crate::policy::check(root, crate::policy::Action::EditorRead)?;
    let root = root.canonicalize()?;
    let db = open(database, &root)?;
    let (files, skipped, limited) = paths(&root)?;
    let mut result = Update {
        skipped,
        limited,
        ..Update::default()
    };
    let generation = db
        .query("SELECT COALESCE(MAX(generation),0)+1 FROM files", &[])?
        .first()
        .copied()
        .unwrap_or(1);
    db.query("BEGIN IMMEDIATE", &[])?;
    for path in files {
        let Ok(meta) = path.symlink_metadata() else {
            result.skipped += 1;
            continue;
        };
        let id = path_id(&root, &path);
        let size = meta.len() as i64;
        let modified = stamp(&meta);
        let previous = db.query("SELECT size,modified FROM files WHERE path=?", &[id])?;
        if previous == [size, modified] {
            db.query(
                "UPDATE files SET generation=? WHERE path=?",
                &[generation, id],
            )?;
            result.unchanged += 1;
            continue;
        }
        let doc = Document::open(&root, &path).ok();
        if doc.as_ref().is_none_or(|doc| doc.text().contains('\0')) {
            db.query("DELETE FROM terms WHERE path=?", &[id])?;
            db.query(
                "INSERT OR REPLACE INTO files(path,size,modified,generation) VALUES(?,?,?,?)",
                &[id, size, modified, generation],
            )?;
            result.skipped += 1;
            continue;
        }
        let doc = doc.unwrap();
        db.query("DELETE FROM terms WHERE path=?", &[id])?;
        for token in terms(doc.text()) {
            db.query(
                "INSERT OR IGNORE INTO terms(token,path) VALUES(?,?)",
                &[token, id],
            )?;
        }
        if doc.text().chars().count() > 10_000 {
            db.query(
                "INSERT OR IGNORE INTO terms(token,path) VALUES(?,?)",
                &[i64::MIN, id],
            )?;
        }
        db.query(
            "INSERT OR REPLACE INTO files(path,size,modified,generation) VALUES(?,?,?,?)",
            &[id, size, modified, generation],
        )?;
        result.indexed += 1;
    }
    if !result.limited {
        db.query("DELETE FROM files WHERE generation<>?", &[generation])?;
        db.query(
            "DELETE FROM terms WHERE path NOT IN (SELECT path FROM files)",
            &[],
        )?;
    }
    crate::policy::check(&root, crate::policy::Action::EditorRead)?;
    db.query("COMMIT", &[])?;
    Ok(result)
}
pub fn query(root: &Path, database: &Path, text: &str, symbol: bool) -> io::Result<ResultSet> {
    crate::policy::check(root, crate::policy::Action::EditorRead)?;
    if text.is_empty() || text.len() > 4096 || text.contains(['\n', '\r']) {
        return Err(io::Error::other("Enter one search line"));
    }
    let root = root.canonicalize()?;
    if !database.exists() {
        return Ok(ResultSet {
            matches: if symbol {
                search::symbols(&root, text)?
            } else {
                search::search(&root, text)?
            },
            stale_files: 0,
        });
    }
    let db = open(database, &root)?;
    db.query("BEGIN", &[])?;
    let (files, _, limited) = paths(&root)?;
    let key = text.chars().collect::<Vec<_>>();
    let candidates: BTreeSet<i64> = if symbol || key.len() < 3 {
        db.query_all("SELECT path FROM files", &[])?
            .into_iter()
            .filter_map(|v| v.first().copied())
            .collect()
    } else {
        db.query_all(
            "SELECT path FROM terms WHERE token=? OR token=?",
            &[
                hash(key[..3].iter().collect::<String>().as_bytes()),
                i64::MIN,
            ],
        )?
        .into_iter()
        .filter_map(|v| v.first().copied())
        .collect()
    };
    let mut selected = BTreeSet::new();
    let mut stale = 0;
    for path in files {
        let id = path_id(&root, &path);
        let current = path.symlink_metadata().ok();
        let recorded = db.query("SELECT size,modified FROM files WHERE path=?", &[id])?;
        let changed = current
            .as_ref()
            .is_none_or(|m| recorded != [m.len() as i64, stamp(m)]);
        if changed {
            stale += 1;
        }
        if candidates.contains(&id) || changed {
            selected.insert(path);
        }
    }
    db.query("COMMIT", &[])?;
    let mut matches = search::search_selected(&root, text, symbol, &selected)?;
    matches.limited |= limited;
    Ok(ResultSet {
        matches,
        stale_files: stale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incremental_index_is_opt_in_hashed_and_rechecks_stale_files() {
        let base = std::env::temp_dir().join(format!("kw-index-{}", std::process::id()));
        let root = base.join("project");
        let state = base.join("state");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(&state).unwrap();
        fs::write(
            root.join("main.rs"),
            "pub fn parse_한글() { let private_token = 1; }\n",
        )
        .unwrap();
        fs::write(root.join(".env"), "private_token").unwrap();
        fs::write(root.join("data.bin"), b"a\0b").unwrap();
        let database = state.join("index.sqlite");
        let index_home = base.join("home");
        fs::create_dir(&index_home).unwrap();
        let local = local_path_at(&root, &index_home).unwrap();
        assert!(local.parent().unwrap().is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                local
                    .parent()
                    .unwrap()
                    .metadata()
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o077,
                0
            );
            let linked_home = base.join("linked-home");
            fs::create_dir(&linked_home).unwrap();
            std::os::unix::fs::symlink(&state, linked_home.join(".kitweft")).unwrap();
            assert!(local_path_at(&root, &linked_home).is_err());
        }
        assert!(!database.exists());
        assert_eq!(
            query(&root, &database, "parse", false)
                .unwrap()
                .matches
                .hits
                .len(),
            1
        );
        assert!(!database.exists());
        let first = update(&root, &database).unwrap();
        assert_eq!(first.indexed, 1);
        assert_eq!(update(&root, &database).unwrap().unchanged, 2);
        assert_eq!(
            query(&root, &database, "nomatch", false)
                .unwrap()
                .stale_files,
            0
        );
        assert_eq!(
            query(&root, &database, "parse_한글", true)
                .unwrap()
                .matches
                .hits
                .len(),
            1
        );
        assert!(
            !fs::read(&database)
                .unwrap()
                .windows(13)
                .any(|w| w == b"private_token")
        );
        fs::write(root.join("main.rs"), "pub fn changed_한글() {}\n").unwrap();
        let result = query(&root, &database, "changed", false).unwrap();
        assert_eq!(result.stale_files, 1);
        assert_eq!(result.matches.hits.len(), 1);
        assert!(
            query(&root, &database, "private_token", false)
                .unwrap()
                .matches
                .hits
                .is_empty()
        );
        fs::remove_dir_all(base).unwrap();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SemanticHit {
    pub path: PathBuf,
    pub score: f64,
}

fn cosine(a: &[f64], b: &[f64]) -> io::Result<f64> {
    if a.len() != b.len()
        || a.is_empty()
        || a.len() > 4096
        || a.iter().chain(b).any(|v| !v.is_finite())
    {
        return Err(io::Error::other("Invalid embedding dimensions"));
    }
    let dot = a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let an = a.iter().map(|v| v * v).sum::<f64>().sqrt();
    let bn = b.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !dot.is_finite() || !an.is_finite() || !bn.is_finite() || an == 0. || bn == 0. {
        return Err(io::Error::other("Empty embedding vector"));
    }
    let score = dot / an / bn;
    if !score.is_finite() {
        return Err(io::Error::other("Invalid embedding score"));
    }
    Ok(score.clamp(-1., 1.))
}

fn semantic_inputs(
    root: &Path,
    query: &str,
    candidates: &[PathBuf],
) -> io::Result<Vec<(PathBuf, String)>> {
    crate::policy::check(root, crate::policy::Action::EditorRead)?;
    if candidates.is_empty()
        || candidates.len() > 8
        || query.is_empty()
        || query.len() > 1024
        || crate::memory::sensitive(query)
    {
        return Err(io::Error::other(
            "Select up to eight small files and a safe query",
        ));
    }
    let root = root.canonicalize()?;
    let mut out = Vec::new();
    for path in candidates {
        if !path.is_absolute() || path.is_symlink() {
            return Err(io::Error::other("Choose absolute regular files"));
        }
        let canonical = path.canonicalize()?;
        if !canonical.starts_with(&root)
            || !canonical.is_file()
            || canonical.metadata()?.len() > 4096
            || out.iter().any(|(p, _)| p == &canonical)
        {
            return Err(io::Error::other(
                "Choose distinct saved project files under 4 KiB",
            ));
        }
        let body = std::fs::read_to_string(&canonical)?;
        if crate::memory::sensitive(&body) {
            return Err(io::Error::other("Candidate may contain credentials"));
        }
        out.push((canonical, body));
    }
    Ok(out)
}

fn vectors(body: &[u8], count: usize) -> io::Result<Vec<Vec<f64>>> {
    let value: serde_json::Value = serde_json::from_slice(body)?;
    let rows = value["embeddings"]
        .as_array()
        .ok_or_else(|| io::Error::other("No embeddings returned"))?;
    if rows.len() != count {
        return Err(io::Error::other("Embedding count changed"));
    }
    rows.iter()
        .map(|row| {
            let columns = row
                .as_array()
                .ok_or_else(|| io::Error::other("Invalid embedding"))?;
            if columns.is_empty() || columns.len() > 4096 {
                return Err(io::Error::other("Invalid embedding size"));
            }
            columns
                .iter()
                .map(|v| {
                    v.as_f64()
                        .filter(|n| n.is_finite())
                        .ok_or_else(|| io::Error::other("Invalid embedding value"))
                })
                .collect()
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct SemanticReview {
    pub query: String,
    pub model: String,
    pub excerpts: Vec<(PathBuf, String)>,
    root: PathBuf,
}
pub fn prepare(
    root: &Path,
    query: &str,
    model: &str,
    candidates: &[PathBuf],
) -> io::Result<SemanticReview> {
    let excerpts = semantic_inputs(root, query, candidates)?;
    if !crate::ollama::valid_model(model) || model.len() > 100 {
        return Err(io::Error::other("Choose a local embedding model"));
    }
    crate::policy::check(root, crate::policy::Action::Agent)?;
    crate::policy::check(root, crate::policy::Action::Transfer)?;
    Ok(SemanticReview {
        root: root.canonicalize()?,
        query: query.into(),
        model: model.into(),
        excerpts,
    })
}

fn semantic_at(review: &SemanticReview, port: u16) -> io::Result<Vec<SemanticHit>> {
    let paths = review
        .excerpts
        .iter()
        .map(|(p, _)| p.clone())
        .collect::<Vec<_>>();
    crate::policy::check(&review.root, crate::policy::Action::Agent)?;
    crate::policy::check(&review.root, crate::policy::Action::Transfer)?;
    crate::ollama::require_local(port, &review.model, None)?;
    let inputs = semantic_inputs(&review.root, &review.query, &paths)?;
    if inputs != review.excerpts {
        return Err(io::Error::other("Candidate changed since review"));
    }
    crate::policy::check(&review.root, crate::policy::Action::Agent)?;
    crate::policy::check(&review.root, crate::policy::Action::Transfer)?;
    let payload=serde_json::json!({"model":review.model,"input":std::iter::once(review.query.clone()).chain(inputs.iter().map(|(_,body)|body.clone())).collect::<Vec<_>>(),"truncate":false}).to_string();
    let body = crate::ollama::request(port, crate::ollama::Request::Embed(payload.as_bytes()))?;
    let rows = vectors(&body, inputs.len() + 1)?;
    let mut hits = inputs
        .into_iter()
        .zip(rows.iter().skip(1))
        .map(|((path, _), row)| {
            Ok(SemanticHit {
                path,
                score: cosine(&rows[0], row)?,
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(hits)
}

/// Execute only the exact reviewed local excerpts and destination model.
pub fn execute(root: &Path, review: &SemanticReview) -> io::Result<Vec<SemanticHit>> {
    if root.canonicalize()? != review.root {
        return Err(io::Error::other("Project changed since review"));
    }
    let paths = review
        .excerpts
        .iter()
        .map(|(path, _)| path.clone())
        .collect::<Vec<_>>();
    let fresh = prepare(root, &review.query, &review.model, &paths)?;
    if fresh.excerpts != review.excerpts {
        return Err(io::Error::other("Candidate changed since review"));
    }
    semantic_at(review, crate::ollama::PORT)
}

#[cfg(test)]
mod semantic_tests {
    use super::*;
    #[test]
    fn explicit_local_embedding_ranks_and_rejects_changed_candidates() {
        const CHILD: &str = "KITWEFT_EMBED_TEST";
        if std::env::var_os(CHILD).is_none() {
            let base = std::env::temp_dir().join(format!(
                "kw-embed-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&base).unwrap();
            std::fs::create_dir(base.join("home")).unwrap();
            let result=std::process::Command::new(std::env::current_exe().unwrap())
                .current_dir(&base).env("HOME",base.join("home")).env("USERPROFILE",base.join("home"))
                .env(CHILD,base.file_name().unwrap()).args(["--exact","search_index::semantic_tests::explicit_local_embedding_ranks_and_rejects_changed_candidates"])
                .output().unwrap();
            std::fs::remove_dir_all(base).unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
            return;
        }
        let root = std::env::current_dir().unwrap();
        assert!(
            root.canonicalize()
                .unwrap()
                .starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        assert_eq!(root.file_name(), std::env::var_os(CHILD).as_deref());
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("kw-embed-")
        );
        let first = root.join("first.txt");
        let second = root.join("second.txt");
        use std::io::Write;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&first)
            .unwrap()
            .write_all(b"apple")
            .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&second)
            .unwrap()
            .write_all(b"banana")
            .unwrap();
        let review = prepare(
            &root,
            "fruit",
            "embeddinggemma",
            &[first.clone(), second.clone()],
        )
        .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            crate::ollama::serve_catalog(
                &listener,
                r#"{"models":[{"name":"embeddinggemma:latest"}]}"#,
            );
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut part = [0u8; 4096];
            loop {
                let n = stream.read(&mut part).unwrap();
                request.extend_from_slice(&part[..n]);
                let Some(split) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&request[..split]);
                let len = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .and_then(|n| n.parse::<usize>().ok())
                    })
                    .unwrap();
                if request.len() >= split + 4 + len {
                    let value: serde_json::Value =
                        serde_json::from_slice(&request[split + 4..split + 4 + len]).unwrap();
                    assert_eq!(value["truncate"], false);
                    assert_eq!(value["input"].as_array().unwrap().len(), 3);
                    break;
                }
            }
            let body = r#"{"embeddings":[[1,0],[1,0],[0,1]]}"#;
            write!(
                stream,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        let hits = semantic_at(&review, port).unwrap();
        server.join().unwrap();
        assert_eq!(
            Path::new(&hits[0].path).canonicalize().unwrap(),
            first.canonicalize().unwrap()
        );
        assert_eq!(
            Path::new(&hits[1].path).canonicalize().unwrap(),
            second.canonicalize().unwrap()
        );
        std::fs::write(&first, "changed").unwrap();
        assert!(semantic_at(&review, port).is_err());
        assert!(cosine(&[f64::MAX], &[f64::MAX]).is_err());
        assert_eq!(
            crate::ollama::response_body("Transfer-Encoding: chunked", b"3\r\nabc\r\n0\r\n\r\n")
                .unwrap(),
            b"abc"
        );
        let wide = serde_json::json!({"embeddings":vec![vec![0.123456789_f64;4096];9]}).to_string();
        assert!(wide.len() > 256 * 1024 && wide.len() < 1024 * 1024);
        assert_eq!(vectors(wide.as_bytes(), 9).unwrap()[0].len(), 4096);
    }
}
