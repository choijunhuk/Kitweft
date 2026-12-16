use super::*;

#[derive(Clone, Debug)]
pub struct PinChange {
    pub path: PathBuf,
    pub before: String,
    pub after: String,
    pub version: String,
    root: PathBuf,
    tool: &'static str,
}

pub(super) fn mise_defines(contents: &str, keys: &[&str]) -> bool {
    let mut section = false;
    for line in contents.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            let table = line.trim_matches(['[', ']']).trim();
            section = table == "tools";
            if table
                .strip_prefix("tools.")
                .is_some_and(|k| keys.contains(&k.trim_matches(['"', char::from(39)])))
            {
                return true;
            }
        } else if let Some((name, _)) = line.split_once('=') {
            let key = name.trim();
            if key == "tools" {
                return true;
            }
            let tool = if section {
                Some(key)
            } else {
                key.strip_prefix("tools.")
            };
            if tool.is_some_and(|k| keys.contains(&k.trim_matches(['"', char::from(39)]))) {
                return true;
            }
        }
    }
    false
}

fn simple_pin(text: &str, tool: &str) -> bool {
    let normalized = text.replace("\r\n", "\n");
    let value = match tool {
        "rustc" => normalized
            .strip_prefix("[toolchain]\nchannel = \"")
            .and_then(|s| s.strip_suffix("\"\n").or_else(|| s.strip_suffix('\"'))),
        _ => Some(normalized.trim_end_matches('\n')),
    };
    value.is_some_and(|value| {
        pin_version(value, tool)
            && normalized
                == if tool == "rustc" {
                    format!(
                        "[toolchain]\nchannel = \"{value}\"{}",
                        if text.ends_with('\n') { "\n" } else { "" }
                    )
                } else {
                    format!("{value}{}", if text.ends_with('\n') { "\n" } else { "" })
                }
    })
}

pub fn preview_pin_change(root: &Path, tool: &str, version: &str) -> io::Result<PinChange> {
    let PinPreview {
        root,
        path,
        tool,
        content,
        ..
    } = pin_candidate(root, tool, version)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| io::Error::other("Invalid version file"))?;
    let before =
        manifest(&root, name)?.ok_or_else(|| io::Error::other("Version pin does not exist"))?;
    if !simple_pin(&before, tool) {
        return Err(io::Error::other(
            "Pin has additional settings. Edit it in an editor.",
        ));
    }
    let newline = if before.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let after = if before.ends_with('\n') {
        content.as_str()
    } else {
        content.trim_end_matches('\n')
    }
    .replace('\n', newline);
    Ok(PinChange {
        path,
        before,
        after,
        version: version.to_owned(),
        root,
        tool,
    })
}

pub fn apply_pin_change(review: &PinChange) -> io::Result<()> {
    let fresh = preview_pin_change(&review.root, review.tool, &review.version)?;
    if review.path != fresh.path
        || review.before != fresh.before
        || review.after != fresh.after
        || review.before == review.after
    {
        return Err(io::Error::other("Version pin changed. Review again."));
    }
    let metadata = review.path.symlink_metadata()?;
    let mut temp = review.path.clone();
    temp.set_file_name(format!(
        ".kitweft-pin-{}-{}-{}.tmp",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos(),
        std::process::id(),
        review.tool
    ));
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| {
        output.set_permissions(metadata.permissions())?;
        use std::io::Write as _;
        output.write_all(review.after.as_bytes())?;
        output.sync_all()?;
        if preview_pin_change(&review.root, review.tool, &review.version)?.before != review.before {
            return Err(io::Error::other("Version pin changed during save."));
        }
        // shortcut: external writers between the final read and rename can race; use an OS file lock if concurrent editor updates must be serialized.
        fs::rename(&temp, &review.path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_only_simple_pins_after_review() {
        let dir = std::env::temp_dir().join(format!("kw-pin-change-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (tool, name, before, version, expected) in [
            ("node", ".nvmrc", "20.1.0\n", "22.0.0", "22.0.0\n"),
            (
                "python3",
                ".python-version",
                "3.11.0\n",
                "3.12.1",
                "3.12.1\n",
            ),
            (
                "rustc",
                "rust-toolchain.toml",
                "[toolchain]\nchannel = \"1.80.0\"\n",
                "1.100.1",
                "[toolchain]\nchannel = \"1.100.1\"\n",
            ),
            ("node", ".nvmrc", "20.1.0", "22.0.0", "22.0.0"),
            (
                "python3",
                ".python-version",
                "3.11.0\r\n",
                "3.12.1",
                "3.12.1\r\n",
            ),
            (
                "rustc",
                "rust-toolchain.toml",
                "[toolchain]\r\nchannel = \"1.80.0\"\r\n",
                "1.100.1",
                "[toolchain]\r\nchannel = \"1.100.1\"\r\n",
            ),
        ] {
            let path = dir.join(name);
            fs::write(&path, before).unwrap();
            let review = preview_pin_change(&dir, tool, version).unwrap();
            assert_eq!((&review.before[..], &review.after[..]), (before, expected));
            fs::write(&path, "other edit\n").unwrap();
            assert!(apply_pin_change(&review).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), "other edit\n");
            fs::write(&path, before).unwrap();
            apply_pin_change(&review).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
            assert!(apply_pin_change(&review).is_err());
        }
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn competing_mise_pins_block_creation_and_changes() {
        let dir = std::env::temp_dir().join(format!("kw-mise-pins-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let config = dir.join(".mise.toml");
        fs::write(&config, "[tools]\nnode = '22.0.0'\n").unwrap();
        assert!(preview_pin(&dir, "node", "20.1.0").is_err());
        let pin = preview_pin(&dir, "rustc", "stable").unwrap();
        create_pin(&pin).unwrap();
        let reviewed = preview_pin_change(&dir, "rustc", "nightly").unwrap();
        fs::write(config, "[tools.rust]\nversion = 'stable'\n").unwrap();
        assert!(apply_pin_change(&reviewed).is_err());
        assert_eq!(fs::read_to_string(&pin.path).unwrap(), pin.content);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn competing_and_complex_pins_are_preserved() {
        let dir = std::env::temp_dir().join(format!("kw-pin-complex-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert!(preview_pin_change(&dir, "node", "20.1.0").is_err());
        fs::write(
            dir.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.80.0\"\ncomponents = [\"rustfmt\"]\n",
        )
        .unwrap();
        assert!(preview_pin_change(&dir, "rustc", "1.100.1").is_err());
        fs::write(dir.join(".nvmrc"), "20.1.0\n").unwrap();
        fs::write(dir.join(".tool-versions"), "nodejs 20.1.0\n").unwrap();
        assert!(preview_pin_change(&dir, "node", "22.0.0").is_err());
        fs::remove_file(dir.join(".tool-versions")).unwrap();
        fs::write(dir.join(".node-version"), "20.1.0\n").unwrap();
        assert!(preview_pin_change(&dir, "node", "22.0.0").is_err());
        fs::remove_file(dir.join(".node-version")).unwrap();
        let review = preview_pin_change(&dir, "node", "22.0.0").unwrap();
        let sibling = dir.join(format!(".kitweft-pin-{}-node.tmp", std::process::id()));
        fs::write(&sibling, "existing draft").unwrap();
        apply_pin_change(&review).unwrap();
        fs::write(dir.join(".nvmrc"), "20.1.0\n").unwrap();
        assert_eq!(fs::read_to_string(&sibling).unwrap(), "existing draft");
        fs::remove_file(&sibling).unwrap();
        fs::write(dir.join(".node-version"), "22.0.0\n").unwrap();
        assert!(apply_pin_change(&review).is_err());
        assert_eq!(fs::read_to_string(dir.join(".nvmrc")).unwrap(), "20.1.0\n");
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn symlink_pin_never_replaces_its_target() {
        let dir = std::env::temp_dir().join(format!("kw-pin-link-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("source");
        fs::write(&target, "20.1.0\n").unwrap();
        std::os::unix::fs::symlink(&target, dir.join(".nvmrc")).unwrap();
        assert!(preview_pin_change(&dir, "node", "22.0.0").is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "20.1.0\n");
        fs::remove_dir_all(dir).unwrap();
    }
}
