//! Project-local preferences kept outside the project tree.
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Explorer {
    #[default]
    Left,
    Right,
    Narrow,
    Hidden,
}

impl Explorer {
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Explorer left",
            Self::Right => "Explorer right",
            Self::Narrow => "Compact",
            Self::Hidden => "Focus mode",
        }
    }
    fn value(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Narrow => "narrow",
            Self::Hidden => "hidden",
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Narrow,
            Self::Narrow => Self::Hidden,
            Self::Hidden => Self::Left,
        }
    }
    fn read(value: &Value) -> io::Result<Self> {
        match value.get("explorer").and_then(Value::as_str) {
            None if value.get("explorer").is_none() => Ok(Self::Left),
            Some("left") => Ok(Self::Left),
            Some("right") => Ok(Self::Right),
            Some("narrow") => Ok(Self::Narrow),
            Some("hidden") => Ok(Self::Hidden),
            _ => Err(io::Error::other(
                "Unknown explorer layout. Existing settings preserved.",
            )),
        }
    }
}

/// Fixed choices only. A saved project preference cannot supply a command or arguments.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Ai,
    Editor,
    Shell,
}
impl Program {
    pub fn choices(self) -> &'static [&'static str] {
        match self {
            Self::Ai => &[
                "Automatic",
                "Claude Code",
                "Gemini CLI",
                "Antigravity",
                "Ollama",
                "OpenCode",
                "Aider",
            ],
            Self::Editor => &["VS Code", "VSCodium", "Cursor"],
            Self::Shell if cfg!(windows) => &["cmd", "PowerShell"],
            Self::Shell => &["sh", "bash", "zsh"],
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Ai => "ai_provider",
            Self::Editor => "editor",
            Self::Shell if cfg!(windows) => "windows_shell",
            Self::Shell => "unix_shell",
        }
    }
    fn read(self, data: &Value) -> io::Result<&'static str> {
        match data.get(self.key()) {
            None => Ok(self.choices()[0]),
            Some(value) => self
                .choices()
                .iter()
                .copied()
                .find(|choice| value.as_str() == Some(*choice))
                .ok_or_else(|| io::Error::other("Unknown program preference")),
        }
    }
    pub fn load(self, root: &Path) -> io::Result<&'static str> {
        let data = crate::catalog::details(&settings(root)?)?;
        validate(&data, root)?;
        self.read(&data)
    }
    pub fn select(self, root: &Path, expected: &str, choice: &str) -> io::Result<()> {
        self.write(&settings(root)?, root, expected, choice)
    }
    fn write(self, file: &Path, root: &Path, expected: &str, choice: &str) -> io::Result<()> {
        if !self.choices().contains(&choice) {
            return Err(io::Error::other("Unsupported program"));
        }
        crate::catalog::update_file(file, |data| {
            validate(data, root)?;
            if self.read(data)? != expected {
                return Err(io::Error::other(
                    "Program changed in another window. Reopen preferences.",
                ));
            }
            data["version"] = json!(1);
            data["workspace"] = json!(crate::usage::project_id(root));
            data[self.key()] = json!(choice);
            Ok(())
        })
    }
}

fn settings(root: &Path) -> io::Result<PathBuf> {
    let dir = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("No user settings directory"))?;
    Ok(dir
        .join(".kitweft/layouts")
        .join(format!("{}.json", crate::usage::project_id(root))))
}

pub fn load(root: &Path) -> io::Result<Explorer> {
    let file = settings(root)?;
    let data = crate::catalog::details(&file)?;
    validate(&data, root)?;
    Explorer::read(&data)
}
fn validate(data: &Value, root: &Path) -> io::Result<()> {
    if data.as_object().is_some_and(|o| o.is_empty()) {
        return Ok(());
    }
    if data["version"] != 1 || data["workspace"] != crate::usage::project_id(root) {
        return Err(io::Error::other(
            "Unknown layout version or workspace. Existing settings preserved.",
        ));
    }
    Ok(())
}
pub fn cycle(root: &Path, previous: Explorer) -> io::Result<Explorer> {
    write(&settings(root)?, root, previous)
}
fn write(file: &Path, root: &Path, previous: Explorer) -> io::Result<Explorer> {
    let next = previous.next();
    crate::catalog::update_file(file, |data| {
        validate(data, root)?;
        if Explorer::read(data)? != previous {
            return Err(io::Error::other(
                "Layout changed in another window. Reopen this project.",
            ));
        }
        data["version"] = json!(1);
        data["workspace"] = json!(crate::usage::project_id(root));
        data["explorer"] = json!(next.value());
        Ok(())
    })?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layouts_preserve_unrecognized_fields_and_refuse_stale_writes() {
        let root = std::env::temp_dir().join(format!("kw-layout-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let fresh = root.join("fresh.json");
        assert_eq!(
            write(&fresh, &root, Explorer::Left).unwrap(),
            Explorer::Right
        );
        let file = root.join("settings.json");
        let legacy =
            json!({"version":1,"workspace":crate::usage::project_id(&root),"other":"keep"});
        std::fs::write(&file, legacy.to_string()).unwrap();
        assert_eq!(
            write(&file, &root, Explorer::Left).unwrap(),
            Explorer::Right
        );
        let data = crate::catalog::details(&file).unwrap();
        assert_eq!(data["other"], "keep");
        assert!(write(&file, &root, Explorer::Left).is_err());
        assert_eq!(Explorer::read(&data).unwrap(), Explorer::Right);
        assert!(validate(&data, &root.join("other")).is_err());
        Program::Editor
            .write(&file, &root, "VS Code", "Cursor")
            .unwrap();
        assert_eq!(Program::Ai.read(&legacy).unwrap(), "Automatic");
        Program::Ai
            .write(&file, &root, "Automatic", "Claude Code")
            .unwrap();
        assert!(
            Program::Ai
                .write(&file, &root, "Automatic", "Gemini CLI")
                .is_err()
        );
        Program::Ai
            .write(&file, &root, "Claude Code", "Gemini CLI")
            .unwrap();
        assert!(
            Program::Ai
                .write(&file, &root, "Claude Code", "Ollama")
                .is_err()
        );
        assert!(
            Program::Ai
                .write(&file, &root, "Gemini CLI", "agy --print")
                .is_err()
        );
        assert!(
            Program::Ai
                .write(&file, &root.join("other"), "Gemini CLI", "Antigravity")
                .is_err()
        );
        assert_eq!(
            Program::Ai
                .read(&crate::catalog::details(&file).unwrap())
                .unwrap(),
            "Gemini CLI"
        );
        let foreign = if cfg!(windows) {
            json!({"unix_shell":"zsh"})
        } else {
            json!({"windows_shell":"PowerShell"})
        };
        let shells = Program::Shell.choices();
        assert_eq!(Program::Shell.read(&foreign).unwrap(), shells[0]);
        Program::Shell
            .write(&file, &root, shells[0], shells[1])
            .unwrap();
        assert!(
            Program::Editor
                .write(&file, &root, "VS Code", "VSCodium")
                .is_err()
        );
        assert!(
            Program::Shell
                .write(&file, &root, shells[1], "sh -c task")
                .is_err()
        );
        let data = crate::catalog::details(&file).unwrap();
        assert_eq!(Program::Editor.read(&data).unwrap(), "Cursor");
        assert_eq!(Program::Shell.read(&data).unwrap(), shells[1]);
        assert_eq!(Explorer::read(&data).unwrap(), Explorer::Right);
        assert_eq!(data["other"], "keep");
        std::fs::write(&file, "{\"version\":99}").unwrap();
        assert!(write(&file, &root, Explorer::Left).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"version\":99}");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    pub dock: Option<String>,
    pub tool: String,
    pub explorer: Explorer,
    pub bounds: [i32; 4],
}
impl Preset {
    fn read(value: &Value) -> io::Result<Option<Self>> {
        if value.is_null() {
            return Ok(None);
        }
        let invalid = || io::Error::other("Invalid window preset. Existing settings preserved.");
        let tool = value["tool"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 100 && !s.chars().any(char::is_control))
            .ok_or_else(invalid)?;
        let bounds: [i32; 4] =
            serde_json::from_value(value["bounds"].clone()).map_err(|_| invalid())?;
        if !(1..=32768).contains(&bounds[2]) || !(1..=32768).contains(&bounds[3]) {
            return Err(invalid());
        }
        Ok(Some(Self {
            dock: match &value["dock"] {
                Value::Null => None,
                Value::String(name)
                    if !name.is_empty()
                        && name.len() <= 100
                        && !name.chars().any(char::is_control) =>
                {
                    Some(name.clone())
                }
                _ => return Err(invalid()),
            },
            tool: tool.to_owned(),
            explorer: Explorer::read(value)?,
            bounds,
        }))
    }
    fn json(&self) -> Value {
        json!({"dock":self.dock,"tool":self.tool,"explorer":self.explorer.value(),"bounds":self.bounds})
    }
}

/// Restore only on a display that still contains the saved origin. Otherwise
/// use the first available display and center the window within its usable extent.
pub fn place(bounds: [i32; 4], screens: &[[i32; 4]]) -> Option<(usize, [i32; 4])> {
    let [x, y, w, h] = bounds;
    let mut valid = screens
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, r)| r[2] > 0 && r[3] > 0);
    let first = valid.clone().next()?;
    let found = valid.find(|(_, r)| {
        x >= r[0] && x < r[0].saturating_add(r[2]) && y >= r[1] && y < r[1].saturating_add(r[3])
    });
    let (index, [left, top, width, height]) = found.unwrap_or(first);
    let w = w.max(480).min(width);
    let h = h.max(320).min(height);
    let axis = |v: i32, min: i32, space: i32| {
        if found.is_some() {
            v.clamp(min, min.saturating_add(space))
        } else {
            min.saturating_add(space / 2)
        }
    };
    Some((
        index,
        [axis(x, left, width - w), axis(y, top, height - h), w, h],
    ))
}

fn preset_slot<'a>(data: &'a Value, key: &str) -> io::Result<&'a Value> {
    if !matches!(key, "A" | "B" | "C")
        || (!data["windows"].is_null() && !data["windows"].is_object())
    {
        return Err(io::Error::other("Unsupported window preset"));
    }
    Ok(&data["windows"][key])
}
pub fn preset(root: &Path, key: &str) -> io::Result<Option<Preset>> {
    let data = crate::catalog::details(&settings(root)?)?;
    validate(&data, root)?;
    Preset::read(preset_slot(&data, key)?)
}
pub fn save_preset(
    root: &Path,
    key: &str,
    expected: Option<&Preset>,
    next: &Preset,
) -> io::Result<()> {
    save_window(&settings(root)?, root, key, expected, next)
}
fn save_window(
    file: &Path,
    root: &Path,
    key: &str,
    expected: Option<&Preset>,
    next: &Preset,
) -> io::Result<()> {
    let value = next.json();
    Preset::read(&value)?;
    crate::catalog::update_file(file, |data| {
        validate(data, root)?;
        let slot = preset_slot(data, key)?;
        if Preset::read(slot)?.as_ref() != expected {
            return Err(io::Error::other("Window preset changed. Review again."));
        }
        data["version"] = json!(1);
        data["workspace"] = json!(crate::usage::project_id(root));
        if data["windows"][key].is_null() {
            data["windows"][key] = value.clone();
        } else {
            for k in ["tool", "bounds", "explorer", "dock"] {
                data["windows"][key][k] = value[k].clone();
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod window_tests {
    use super::*;
    #[test]
    fn legacy_presets_have_no_dock_and_unknown_types_are_refused() {
        let mut data = json!({"tool":"Files","bounds":[0,0,1100,720]});
        assert_eq!(Preset::read(&data).unwrap().unwrap().dock, None);
        data["dock"] = json!(true);
        assert!(Preset::read(&data).is_err());
    }
    #[test]
    fn unplugged_and_negative_displays_keep_the_window_visible() {
        let screens = [[0, 0, 1000, 720], [-1800, -30, 1800, 1200]];
        assert_eq!(
            place([-1800, 0, 1100, 800], &screens),
            Some((1, [-1800, 0, 1100, 800]))
        );
        assert_eq!(
            place([-1800, -30, 800, 600], &screens[..1]),
            Some((0, [100, 60, 800, 600]))
        );
        assert_eq!(
            place([999, 710, 4000, 3000], &screens),
            Some((0, [0, 0, 1000, 720]))
        );
        assert_eq!(place([i32::MAX, i32::MIN, 600, 400], &[[0, 0, 0, 0]]), None);
    }
    #[test]
    fn saving_one_preset_preserves_other_slots_and_rejects_stale_replacement() {
        let root = std::env::temp_dir().join(format!("kw-window-layout-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("layout.json");
        let a = Preset {
            dock: Some("AI usage".into()),
            tool: "Files".into(),
            explorer: Explorer::Right,
            bounds: [-20, 0, 800, 600],
        };
        let b = Preset {
            tool: "Processes".into(),
            explorer: Explorer::Hidden,
            ..a.clone()
        };
        save_window(&file, &root, "A", None, &a).unwrap();
        save_window(&file, &root, "B", None, &b).unwrap();
        assert!(save_window(&file, &root, "A", None, &b).is_err());
        assert!(save_window(&file, &root, "D", None, &a).is_err());
        let saved = crate::catalog::details(&file).unwrap();
        assert_eq!(Preset::read(&saved["windows"]["A"]).unwrap(), Some(a));
        assert_eq!(Preset::read(&saved["windows"]["B"]).unwrap(), Some(b));
        std::fs::remove_dir_all(root).unwrap();
    }
}
