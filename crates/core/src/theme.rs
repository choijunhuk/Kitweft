//! Portable, data-only preferences. No external font, icon or script paths.
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Theme {
    pub accent: &'static str,
    pub font: &'static str,
    pub compact: bool,
    pub icons: bool,
    pub motion: bool,
    pub opacity: u8,
}
impl Default for Theme {
    fn default() -> Self {
        Self {
            accent: "mint",
            font: "system",
            compact: false,
            icons: false,
            motion: false,
            opacity: 100,
        }
    }
}
impl Theme {
    pub fn parse(input: &str) -> io::Result<Self> {
        if input.len() > 1024 {
            return Err(io::Error::other("Theme exceeds 1 KiB"));
        }
        Self::decode(&serde_json::from_str(input)?)
    }
    fn decode(v: &Value) -> io::Result<Self> {
        let invalid = || io::Error::other("Use only the listed theme settings and values");
        if v["version"] != 1 || v.as_object().is_none_or(|o| o.len() != 7) {
            return Err(invalid());
        }
        Ok(Self {
            accent: ["mint", "sky", "amber", "lilac"]
                .into_iter()
                .find(|&a| v["accent"] == a)
                .ok_or_else(invalid)?,
            font: ["system", "mono", "serif"]
                .into_iter()
                .find(|&a| v["font"] == a)
                .ok_or_else(invalid)?,
            compact: v["compact"].as_bool().ok_or_else(invalid)?,
            icons: v["icons"].as_bool().ok_or_else(invalid)?,
            motion: v["motion"].as_bool().ok_or_else(invalid)?,
            opacity: v["opacity"]
                .as_u64()
                .filter(|n| (75..=100).contains(n))
                .ok_or_else(invalid)? as u8,
        })
    }
    fn json(self) -> Value {
        json!({"version":1,"accent":self.accent,"font":self.font,"icons":self.icons,"compact":self.compact,"motion":self.motion,"opacity":self.opacity})
    }
    pub fn portable(self) -> String {
        self.json().to_string()
    }
    pub fn load() -> io::Result<Self> {
        read(&file()?)
    }
    pub fn save(self, previous: Self) -> io::Result<()> {
        save(&file()?, previous, self)
    }
}
fn file() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("No settings folder"))?;
    Ok(home.join(".kitweft/theme.json"))
}
fn saved_error(e: io::Error) -> io::Error {
    io::Error::other(format!(
        "Saved theme file unreadable or incompatible. Existing file preserved. {e}"
    ))
}
fn read(path: &Path) -> io::Result<Theme> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Theme::default()),
        Err(e) => Err(e),
        Ok(_) => crate::catalog::details(path)
            .and_then(|v| Theme::decode(&v))
            .map_err(saved_error),
    }
}
fn save(path: &Path, previous: Theme, next: Theme) -> io::Result<()> {
    Theme::decode(&next.json())?;
    let exists = path.symlink_metadata().is_ok();
    crate::catalog::update_file(path, |v| {
        let current = if !exists && v == &json!({}) {
            Theme::default()
        } else {
            Theme::decode(v).map_err(saved_error)?
        };
        if current != previous {
            return Err(io::Error::other(
                "Theme changed. Reload before replacing it.",
            ));
        }
        *v = next.json();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_theme_rejects_unknown_data_and_stale_updates() {
        let folder = std::env::temp_dir().join(format!(
            "kitweft-theme-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("theme.json");
        let default = read(&file).unwrap();
        let custom = Theme {
            accent: "amber",
            icons: true,
            opacity: 85,
            ..default
        };
        assert_eq!(Theme::parse(&custom.portable()).unwrap(), custom);
        for (k, v) in [
            ("file", json!("/tmp/icon")),
            ("opacity", json!(74)),
            ("font", json!("url")),
            ("icons", json!(1)),
            ("version", json!(2)),
        ] {
            let mut values = custom.json();
            values[k] = v;
            assert!(Theme::parse(&values.to_string()).is_err());
        }
        save(&file, default, custom).unwrap();
        assert!(save(&file, default, default).is_err());
        assert_eq!(read(&file).unwrap(), custom);
        std::fs::write(&file, b"{}").unwrap();
        assert!(save(&file, default, default).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{}");
        assert!(read(&file).unwrap_err().to_string().contains("file"));
        assert_eq!(
            Theme::parse(&serde_json::to_string_pretty(&custom.json()).unwrap()).unwrap(),
            custom
        );
        std::fs::remove_dir_all(folder).unwrap();
    }
}
