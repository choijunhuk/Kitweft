//! Carry a single reviewed selection between projects without copying package bodies.
use super::*;
use std::{io::Write, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Pin {
    kind: Kind,
    name: String,
    role: Option<String>,
    version: String,
    sha256: String,
}
impl Pin {
    fn document(&self) -> io::Result<String> {
        let data = serde_json::json!({"schema":1,"kind":library_kind(&self.kind)?,"name":self.name,"role":self.role,"version":self.version,"sha256":self.sha256});
        Ok(data.to_string())
    }
    fn description(&self) -> String {
        format!(
            "{:?} · {} · {} · {} · SHA-256 {}",
            self.kind,
            self.name,
            self.role.as_deref().unwrap_or("project"),
            self.version,
            self.sha256
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    root: PathBuf,
    file: PathBuf,
    export: bool,
    pin: Pin,
    before: Option<Pin>,
}
impl Review {
    pub fn description(&self) -> String {
        let direction = if self.export { "Export" } else { "Import" };
        let previous = self
            .before
            .as_ref()
            .map_or("inactive", |p| p.version.as_str());
        format!(
            "{direction} · {}\nProject {} · current {previous}\n{}",
            self.file.display(),
            self.root.display(),
            self.pin.description()
        )
    }
}
#[derive(Clone)]
pub struct Undo(Review);
impl Undo {
    pub fn description(&self) -> String {
        format!(
            "{} · restore {}",
            self.0.pin.description(),
            self.0
                .before
                .as_ref()
                .map_or("inactive", |p| p.version.as_str())
        )
    }
}
fn invalid() -> io::Error {
    io::Error::other("Invalid or changed selection. Review the local package and pin again.")
}
fn selected(path: &Path) -> io::Result<Option<String>> {
    match selected_version(&path.join("current")) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
impl Library {
    fn pin_path(&self, file: &Path) -> io::Result<PathBuf> {
        if !file.is_absolute() || file.extension().is_none_or(|v| v != "json") || file.is_symlink()
        {
            return Err(io::Error::other(
                "Choose an absolute JSON file without links",
            ));
        }
        let parent = file.parent().ok_or_else(invalid)?.canonicalize()?;
        if parent.starts_with(&self.folder) || !parent.is_dir() {
            return Err(invalid());
        }
        Ok(parent.join(file.file_name().ok_or_else(invalid)?))
    }
    fn pin(&self, kind: &Kind, name: &str, role: Option<&str>, version: &str) -> io::Result<Pin> {
        if !library_name(version)
            || version.len() > 40
            || [name, version, role.unwrap_or("")]
                .iter()
                .any(|v| crate::memory::sensitive(v))
        {
            return Err(invalid());
        }
        let dir = self.path(kind, name, role)?;
        let target = dir.join(format!("{}.md", encoded(version)));
        let meta = target.symlink_metadata()?;
        if !meta.is_file() || meta.len() > 128 * 1024 {
            return Err(invalid());
        }
        let info = read(&dir.join(format!("{}.json", encoded(version))))?.ok_or_else(invalid)?;
        let data: serde_json::Value = serde_json::from_str(&info)?;
        if data["version"] != version || !data["source"].is_string() {
            return Err(invalid());
        }
        Ok(Pin {
            kind: kind.clone(),
            name: name.into(),
            role: role.map(str::to_owned),
            version: version.into(),
            sha256: crate::updates::digest(&target)?,
        })
    }
    pub fn preview_export(
        &self,
        file: &Path,
        kind: &Kind,
        name: &str,
        role: Option<&str>,
    ) -> io::Result<Review> {
        crate::policy::check(&self.root, crate::policy::Action::Transfer)?;
        let file = self.pin_path(file)?;
        if file.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let version = selected_version(&self.path(kind, name, role)?.join("current"))?;
        let pin = self.pin(kind, name, role, &version)?;
        Ok(Review {
            root: self.root.clone(),
            file,
            export: true,
            before: Some(pin.clone()),
            pin,
        })
    }
    pub fn preview_import(&self, file: &Path) -> io::Result<Review> {
        let file = self.pin_path(file)?;
        let meta = file.symlink_metadata()?;
        if !meta.is_file() || meta.len() > 2048 {
            return Err(invalid());
        }
        let mut raw = String::new();
        fs::File::open(&file)?.take(2049).read_to_string(&mut raw)?;
        let data: serde_json::Value = serde_json::from_str(&raw)?;
        let kind = match data["kind"].as_str() {
            Some("skill") => Kind::Skill,
            Some("agent") => Kind::Agent,
            _ => return Err(invalid()),
        };
        let name = data["name"].as_str().ok_or_else(invalid)?;
        let role = data["role"].as_str();
        let version = data["version"].as_str().ok_or_else(invalid)?;
        let pin = self.pin(&kind, name, role, version)?;
        // Canonical bytes reject extra fields and duplicate keys as well as a different digest.
        if pin.document()? != raw {
            return Err(invalid());
        }
        let before = selected(&self.path(&kind, name, role)?)?
            .map(|v| self.pin(&kind, name, role, &v))
            .transpose()?;
        Ok(Review {
            root: self.root.clone(),
            file,
            export: false,
            pin,
            before,
        })
    }
    pub fn apply_pin(&self, review: &Review) -> io::Result<Option<Undo>> {
        if self.root != review.root {
            return Err(invalid());
        }
        let p = &review.pin;
        let dir = self.path(&p.kind, &p.name, p.role.as_deref())?;
        let _lock = selection_lock(&dir)?;
        if review.export {
            if self.preview_export(&review.file, &p.kind, &p.name, p.role.as_deref())? != *review {
                return Err(invalid());
            }
            crate::shared::publish_new(&review.file, |file| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    file.set_permissions(fs::Permissions::from_mode(0o600))?;
                }
                file.write_all(p.document()?.as_bytes())
            })?;
            return Ok(None);
        }
        if self.preview_import(&review.file)? != *review {
            return Err(invalid());
        }
        if review.before.as_ref() == Some(p) {
            return Ok(None);
        }
        Self::select_locked(&dir, &p.version)?;
        Ok(Some(Undo(review.clone())))
    }
    pub fn undo_pin(&self, undo: &Undo) -> io::Result<()> {
        let p = &undo.0.pin;
        if self.root != undo.0.root {
            return Err(invalid());
        }
        let dir = self.path(&p.kind, &p.name, p.role.as_deref())?;
        let _lock = selection_lock(&dir)?;
        if selected(&dir)?.as_ref() != Some(&p.version)
            || self.pin(&p.kind, &p.name, p.role.as_deref(), &p.version)? != *p
        {
            return Err(invalid());
        }
        if let Some(prior) = &undo.0.before {
            if self.pin(
                &prior.kind,
                &prior.name,
                prior.role.as_deref(),
                &prior.version,
            )? != *prior
            {
                return Err(invalid());
            }
            Self::select_locked(&dir, &prior.version)
        } else {
            fs::remove_file(dir.join("current"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn install(lib: &Library, file: &Path, version: &str, body: &str) {
        fs::write(file, body).unwrap();
        lib.install(
            &Package {
                kind: Kind::Skill,
                name: "review".into(),
                version: version.into(),
                role: Some("Lead".into()),
                source: "private-source-label".into(),
                current: false,
            },
            file,
            body,
        )
        .unwrap();
    }
    #[test]
    fn pins_are_portable_data_only_and_stale_changes_never_override_selections() {
        let base = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "kw-pins-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&base).unwrap();
        let project = |id: &str| {
            let dir = base.join(id);
            fs::create_dir(&dir).unwrap();
            Library::at(&base.join("library"), &dir).unwrap()
        };
        let source = project("a");
        let dest = project("b");
        let file = base.join("text.md");
        let path = base.join("review.json");
        let kind = Kind::Skill;
        let role = Some("Lead");
        let body = "TOKEN=only-in-local-text";
        install(&source, &file, "2", body);
        let export = source.preview_export(&path, &kind, "review", role).unwrap();
        assert!(!path.exists());
        assert!(dest.apply_pin(&export).is_err());
        source.apply_pin(&export).unwrap();
        assert!(source.apply_pin(&export).is_err());
        let saved = fs::read_to_string(&path).unwrap();
        for secret in [body, "private-source-label", base.to_str().unwrap()] {
            assert!(!saved.contains(secret));
        }
        assert!(dest.preview_import(&path).is_err());
        install(&dest, &file, "2", "different package");
        assert!(dest.preview_import(&path).is_err());
        let dir = dest.path(&kind, "review", role).unwrap();
        fs::write(dir.join("32.md"), body).unwrap();
        install(&dest, &file, "1", "older");
        let review = dest.preview_import(&path).unwrap();
        assert_eq!(dest.reviewed_text(&kind, "review", role).unwrap(), "older");
        fs::write(&path, saved.replacen('{', "{\"schema\":1,", 1)).unwrap();
        assert!(dest.apply_pin(&review).is_err());
        fs::write(&path, &saved).unwrap();
        fs::write(dir.join("32.md"), "changed").unwrap();
        assert!(dest.apply_pin(&review).is_err());
        fs::write(dir.join("32.md"), body).unwrap();
        dest.remove(&kind, "review", role, "1").unwrap();
        assert!(dest.apply_pin(&review).is_err());
        let activate = dest.preview_import(&path).unwrap();
        let undo = dest.apply_pin(&activate).unwrap().unwrap();
        assert_eq!(dest.reviewed_text(&kind, "review", role).unwrap(), body);
        assert!(dest.reviewed_text(&kind, "review", None).is_err());
        assert!(source.undo_pin(&undo).is_err());
        dest.undo_pin(&undo).unwrap();
        assert!(dest.reviewed_text(&kind, "review", role).is_err());
        dest.select(&kind, "review", role, "1").unwrap();
        let undo = dest.apply_pin(&review).unwrap().unwrap();
        dest.undo_pin(&undo).unwrap();
        assert_eq!(dest.reviewed_text(&kind, "review", role).unwrap(), "older");
        assert!(dest.undo_pin(&undo).is_err());
        assert!(
            dest.preview_export(&base.join("a.json"), &Kind::Mcp, "review", role)
                .is_err()
        );
        assert_eq!(decoded("a가"), None);
        fs::remove_dir_all(base).unwrap();
    }
}
