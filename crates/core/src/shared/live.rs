//! Cooperating clients serialize writes on a shared filesystem and keep the project file separate.
use super::{Document, Exchange, LIMIT, check_publish, merge, read, sensitive_git_path};
use std::{fs, io, path::Path, sync::Arc};

#[derive(Clone)]
pub struct LiveSession {
    snapshot: Arc<Exchange>,
    writable: bool,
    parent: DirectoryId,
}
pub enum SyncResult {
    Synced(LiveSession),
    Conflict(LiveSession),
}

#[cfg(unix)]
type DirectoryId = (u64, u64);
#[cfg(not(unix))]
type DirectoryId = std::time::SystemTime;

fn directory(review: &Exchange) -> io::Result<DirectoryId> {
    let parent = review.folder.join(&review.relative);
    let parent = parent
        .parent()
        .ok_or_else(|| io::Error::other("No shared directory"))?;
    if parent.canonicalize()? != parent
        || !parent.is_dir()
        || review.root.canonicalize()? != review.root
    {
        return Err(io::Error::other("Workspace or shared directory moved"));
    }
    let metadata = fs::symlink_metadata(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    metadata.created()
}

fn check_text(text: &str) -> io::Result<()> {
    if text.len() as u64 > LIMIT || text.contains('\0') || crate::memory::sensitive(text) {
        return Err(io::Error::other(
            "Live sharing paused. Review size, binary data or possible secrets.",
        ));
    }
    Ok(())
}
impl LiveSession {
    pub fn join(review: &Exchange, write: bool) -> io::Result<Self> {
        if write {
            check_publish(&review.root)?;
        }
        let fresh = Exchange::preview(&review.root, &review.folder, &review.relative)?;
        if !fresh.same_target(review)
            || fresh.local != review.local
            || fresh.remote != review.remote
        {
            return Err(io::Error::other(
                "Copies changed. Compare again before joining.",
            ));
        }
        if sensitive_git_path(&fresh.relative.to_string_lossy().replace('\\', "/")) {
            return Err(io::Error::other("Sensitive file cannot be shared live"));
        }
        check_text(
            fresh
                .remote
                .as_deref()
                .ok_or_else(|| io::Error::other("Publish a shared copy before joining"))?,
        )?;
        Ok(Self {
            parent: directory(&fresh)?,
            snapshot: Arc::new(fresh),
            writable: write,
        })
    }
    pub fn text(&self) -> &str {
        self.snapshot
            .remote
            .as_deref()
            .expect("joined existing document")
    }
    pub fn relative(&self) -> &Path {
        &self.snapshot.relative
    }
    pub fn shared_path(&self) -> std::path::PathBuf {
        self.snapshot.folder.join(&self.snapshot.relative)
    }
    pub fn writable(&self) -> bool {
        self.writable
    }
    pub fn rebase(submitted: &str, current: &str, synced: &str) -> Option<String> {
        if [submitted, current, synced]
            .iter()
            .any(|s| s.len() as u64 > LIMIT)
        {
            return None;
        }
        if submitted == synced || current == synced {
            return Some(current.to_owned());
        }
        if submitted == current {
            return Some(synced.to_owned());
        }
        merge::merge(submitted, current, synced).filter(|s| s.len() as u64 <= LIMIT)
    }
    fn current(&self) -> io::Result<String> {
        let snapshot = &self.snapshot;
        if directory(snapshot)? != self.parent {
            return Err(io::Error::other(
                "Shared directory replaced. Compare again.",
            ));
        }
        let content = read(&snapshot.folder, &snapshot.relative)?;
        check_text(&content)?;
        Ok(content)
    }
    fn with_text(&self, text: String) -> Self {
        if text == self.text() {
            return self.clone();
        }
        let old = &self.snapshot;
        Self {
            snapshot: Arc::new(Exchange {
                root: old.root.clone(),
                folder: old.folder.clone(),
                relative: old.relative.clone(),
                local: old.local.clone(),
                remote: Some(text),
            }),
            ..self.clone()
        }
    }
    pub fn sync(&self, draft: &str) -> io::Result<SyncResult> {
        self.sync_inner(draft, false)
    }
    /// A conflict decision is valid only for the shared bytes presented for review.
    pub fn apply_review(&self, draft: &str) -> io::Result<SyncResult> {
        self.sync_inner(draft, true)
    }
    fn sync_inner(&self, draft: &str, reviewed: bool) -> io::Result<SyncResult> {
        if draft == self.text() && !reviewed {
            return Ok(SyncResult::Synced(self.with_text(self.current()?)));
        }
        if !self.writable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Read-only session",
            ));
        }
        let snapshot = &self.snapshot;
        check_text(draft)?;
        check_publish(&snapshot.root)?;
        if directory(snapshot)? != self.parent {
            return Err(io::Error::other("Shared directory changed"));
        }
        let _lock = snapshot.lock()?;
        let remote = self.current()?;
        if reviewed && remote != self.text() {
            return Ok(SyncResult::Conflict(self.with_text(remote)));
        }
        let Some(text) = Self::rebase(self.text(), draft, &remote) else {
            return Ok(SyncResult::Conflict(self.with_text(remote)));
        };
        check_text(&text)?;
        if text != remote {
            let path = snapshot.folder.join(&snapshot.relative);
            super::require_write_access(&path)?;
            let mut document = Document::open(&snapshot.folder, &path)?;
            if document.text() != remote || directory(snapshot)? != self.parent {
                return Err(io::Error::other(
                    "Shared document changed. Retry synchronization.",
                ));
            }
            check_publish(&snapshot.root)?;
            document.save(&text)?;
        }
        Ok(SyncResult::Synced(self.with_text(text)))
    }
    pub fn save_local(&self) -> io::Result<Self> {
        if !self.writable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Read-only session",
            ));
        }
        check_publish(&self.snapshot.root)?;
        let snapshot = &self.snapshot;
        if self.current()? != self.text() {
            return Err(io::Error::other(
                "Shared copy changed. Synchronize before saving.",
            ));
        }
        let mut doc = Document::open(&snapshot.root, &snapshot.root.join(&snapshot.relative))?;
        if doc.text() != snapshot.local {
            return Err(io::Error::other(
                "Project file changed. Preserve your draft and compare again.",
            ));
        }
        if doc.text() == self.text() {
            return Ok(self.clone());
        }
        super::require_write_access(doc.path())?;
        doc.save(self.text())?;
        Ok(Self {
            snapshot: Arc::new(Exchange {
                root: snapshot.root.clone(),
                folder: snapshot.folder.clone(),
                relative: snapshot.relative.clone(),
                local: self.text().to_owned(),
                remote: snapshot.remote.clone(),
            }),
            ..self.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, sync::Barrier, thread};
    const BASE: &str = "first\r\n가운데\r\nlast\r\n";
    struct Room(PathBuf);
    impl Room {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("kw-live-doc-{name}-{}", std::process::id()));
            fs::create_dir(&root).unwrap();
            for user in ["a", "b", "room"] {
                fs::create_dir(root.join(user)).unwrap();
                fs::write(root.join(user).join("note.md"), BASE).unwrap();
            }
            Self(root.canonicalize().unwrap())
        }
        fn review(&self, name: &str) -> Exchange {
            Exchange::preview(
                &self.0.join(name),
                &self.0.join("room"),
                Path::new("note.md"),
            )
            .unwrap()
        }
        fn join(&self, name: &str, write: bool) -> LiveSession {
            LiveSession::join(&self.review(name), write).unwrap()
        }
    }
    impl Drop for Room {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn synced(session: &LiveSession, draft: &str) -> LiveSession {
        let SyncResult::Synced(next) = session.sync(draft).unwrap() else {
            panic!("unexpected conflict")
        };
        next
    }
    #[test]
    fn concurrent_publish_preserves_both_edits_and_project_copies() {
        let room = Room::new("parallel");
        let a = room.join("a", true);
        let b = room.join("b", true);
        let watcher = room.join("b", false);
        let barrier = Arc::new(Barrier::new(2));
        let send = |session: LiveSession, draft: String| {
            let barrier = barrier.clone();
            thread::spawn(move || {
                barrier.wait();
                synced(&session, &draft)
            })
        };
        let left = send(a, BASE.replace("first", "처음"));
        let right = send(b, BASE.replace("last", "마지막"));
        let (a, b) = (left.join().unwrap(), right.join().unwrap());
        let expected = "처음\r\n가운데\r\n마지막\r\n";
        for participant in [&a, &b, &watcher] {
            let current = synced(participant, participant.text());
            assert_eq!(current.text(), expected);
        }
        assert_eq!(room.review("a").local, BASE);
        assert_eq!(room.review("b").local, BASE);
        assert!(watcher.sync("unauthorized").is_err());
        assert!(synced(&watcher, watcher.text()).save_local().is_err());
        let saved = synced(&a, a.text()).save_local().unwrap();
        assert_eq!(saved.text(), expected);
        assert_eq!(room.review("a").local, expected);
        assert_eq!(room.review("b").local, BASE);
    }
    #[test]
    fn reviewed_resolution_refuses_stale_peer_even_for_disjoint_changes() {
        let room = Room::new("stale-hunks");
        let editor = room.join("a", true);
        let viewer = room.join("b", false);
        let draft = format!("{BASE}draft\n");
        assert!(viewer.apply_review(&draft).is_err());
        let peer = format!("peer\n{BASE}");
        let shared = room.0.join("room/note.md");
        fs::write(&shared, &peer).unwrap();
        for version in [&draft[..], BASE] {
            let SyncResult::Conflict(latest) = editor.apply_review(version).unwrap() else {
                panic!("stale peer accepted")
            };
            assert_eq!(latest.text(), peer);
            assert_eq!(fs::read_to_string(&shared).unwrap(), peer);
        }
        let review = room.join("a", true);
        assert!(review.apply_review("password=confidential").is_err());
        assert_eq!(fs::read_to_string(&shared).unwrap(), peer);
        let SyncResult::Synced(updated) = review.apply_review(&draft).unwrap() else {
            panic!()
        };
        assert_eq!(updated.text(), draft);
        assert_eq!(room.review("a").local, BASE);
    }
    #[test]
    fn overlapping_changes_and_disconnect_never_overwrite_a_peer() {
        let room = Room::new("conflict");
        let a = room.join("a", true);
        let b = room.join("b", true);
        let published = BASE.replace("가운데", "one");
        let proposed = BASE.replace("가운데", "two");
        synced(&a, &published);
        let path = room.0.join("room/note.md");
        let missing = path.with_extension("offline");
        fs::rename(&path, &missing).unwrap();
        assert!(b.sync(&proposed).is_err());
        assert!(!path.exists());
        fs::rename(missing, &path).unwrap();
        let SyncResult::Conflict(current) = b.sync(&proposed).unwrap() else {
            panic!("expected conflict")
        };
        assert_eq!(current.text(), published);
        assert_eq!(fs::read_to_string(&path).unwrap(), published);
        assert!(b.save_local().is_err());
        fs::write(room.0.join("b/note.md"), "external modification").unwrap();
        assert!(current.save_local().is_err());
        assert_eq!(room.review("b").local, "external modification");
        let next = synced(&current, &proposed);
        assert_eq!(next.text(), proposed);
    }
    #[test]
    fn read_only_files_are_not_replaced_by_rename() {
        let room = Room::new("readonly");
        let session = room.join("a", true);
        let path = session.shared_path();
        let permissions = path.metadata().unwrap().permissions();
        let mut readonly = permissions.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&path, readonly).unwrap();
        assert!(session.sync("proposed").is_err());
        assert!(room.review("a").apply(true).is_err());
        assert_eq!(synced(&room.join("b", false), BASE).text(), BASE);
        fs::set_permissions(&path, permissions).unwrap();
        assert_eq!(synced(&session, "proposed").text(), "proposed");
    }

    #[test]
    fn review_and_live_publish_recheck_sensitive_content_and_parent() {
        let room = Room::new("private");
        let plan = room.review("a");
        let a = LiveSession::join(&plan, true).unwrap();
        assert!(a.sync("API_KEY=do-not-publish").is_err());
        assert!(a.sync("binary\0data").is_err());
        assert!(a.sync(&"x".repeat(LIMIT as usize + 1)).is_err());
        assert_eq!(room.review("a").remote.as_deref(), Some(BASE));
        fs::write(room.0.join("room/note.md"), "changed").unwrap();
        assert!(LiveSession::join(&plan, true).is_err());
        fs::rename(room.0.join("room"), room.0.join("original")).unwrap();
        fs::create_dir(room.0.join("room")).unwrap();
        fs::write(room.0.join("room/note.md"), BASE).unwrap();
        assert!(a.sync("must not replace").is_err());
        assert_eq!(room.review("a").remote.as_deref(), Some(BASE));
    }
}
