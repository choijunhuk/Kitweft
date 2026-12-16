//! Discover the Unity Hub Editor version required by one local project.
use super::*;

fn invalid() -> io::Error {
    io::Error::other("Expected an unlocked Unity project with a valid editor version")
}

pub(super) fn version(root: &Path) -> io::Result<String> {
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(invalid());
    }
    for path in [
        root.join("Assets"),
        root.join("ProjectSettings"),
        root.join("ProjectSettings/ProjectVersion.txt"),
    ] {
        if path.symlink_metadata()?.file_type().is_symlink() {
            return Err(invalid());
        }
    }
    if !root.join("Assets").is_dir() || !root.join("ProjectSettings").is_dir() {
        return Err(invalid());
    }
    let file = root.join("ProjectSettings/ProjectVersion.txt");
    let meta = file.symlink_metadata()?;
    if !meta.is_file() || meta.len() > 4096 {
        return Err(invalid());
    }
    let temp = root.join("Temp");
    if temp
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(invalid());
    }
    let lock = temp.join("UnityLockfile");
    match lock.symlink_metadata() {
        Ok(_) => return Err(io::Error::other("Unity project is already open")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    let mut text = String::new();
    fs::File::open(file)?.take(4097).read_to_string(&mut text)?;
    if text.len() > 4096 {
        return Err(invalid());
    }
    let mut values = text
        .lines()
        .filter_map(|line| line.strip_prefix("m_EditorVersion: "));
    let value = values.next().ok_or_else(invalid)?.trim();
    let mut parts = value.split('.');
    let numeric = parts
        .next()
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        && parts
            .next()
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
    let tail = parts.next().unwrap_or_default();
    let build = tail.bytes().position(|c| c.is_ascii_alphabetic());
    let valid_build = build.is_some_and(|i| {
        i > 0
            && tail[..i].bytes().all(|c| c.is_ascii_digit())
            && matches!(tail.as_bytes()[i], b'a' | b'b' | b'f' | b'p')
            && tail[i + 1..].bytes().all(|c| c.is_ascii_digit())
            && tail.len() > i + 1
    });
    if values.next().is_some()
        || !numeric
        || !valid_build
        || parts.next().is_some()
        || value.is_empty()
        || value.len() > 48
        || value.starts_with('.')
        || value.contains("..")
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'.')
    {
        return Err(invalid());
    }
    Ok(value.into())
}

fn editor(base: &Path, value: &str) -> PathBuf {
    #[cfg(target_os = "macos")]
    let relative = "Unity.app/Contents/MacOS/Unity";
    #[cfg(target_os = "windows")]
    let relative = "Editor/Unity.exe";
    #[cfg(target_os = "linux")]
    let relative = "Editor/Unity";
    base.join(value).join(relative)
}

fn install_bases() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    return vec!["/Applications/Unity/Hub/Editor".into()];
    #[cfg(target_os = "windows")]
    return std::env::var_os("ProgramFiles")
        .map(|path| vec![PathBuf::from(path).join("Unity/Hub/Editor")])
        .unwrap_or_default();
    #[cfg(target_os = "linux")]
    return std::env::var_os("HOME")
        .map(|path| {
            vec![
                PathBuf::from(path).join("Unity/Hub/Editor"),
                "/opt/Unity/Hub/Editor".into(),
            ]
        })
        .unwrap_or_else(|| vec!["/opt/Unity/Hub/Editor".into()]);
}

pub(super) fn discover(root: &Path) -> Option<PathBuf> {
    let value = version(root).ok()?;
    let root = root.canonicalize().ok()?;
    install_bases().into_iter().find_map(|base| {
        let candidate = editor(&base, &value);
        executable(&candidate, &root).ok().map(|_| candidate)
    })
}

pub(super) fn arguments(root: &Path, program: &Path) -> io::Result<Vec<String>> {
    let root = root.canonicalize()?;
    let value = version(&root)?;
    let resolved = executable(program, &root)?;
    let expected = install_bases()
        .into_iter()
        .any(|base| executable(&editor(&base, &value), &root).ok().as_ref() == Some(&resolved));
    if !expected {
        return Err(invalid());
    }
    let root_text = root.to_str().ok_or_else(invalid)?;
    Ok(vec!["-projectPath".into(), root_text.into()])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires an installed Unity Hub Editor 6000.3.27f1; no application launch"]
    fn installed_editor_matches_fixture_without_launching() {
        let installed =
            Path::new("/Applications/Unity/Hub/Editor/6000.3.27f1/Unity.app/Contents/MacOS/Unity");
        assert!(installed.is_file());
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-unity-installed-{}", std::process::id()));
        let project = base.join("project");
        fs::create_dir_all(project.join("ProjectSettings")).unwrap();
        fs::create_dir(project.join("Assets")).unwrap();
        fs::write(
            project.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.3.27f1\n",
        )
        .unwrap();
        assert_eq!(discover(&project).as_deref(), Some(installed));
        let settings = base.join("settings.json");
        let tools = super::super::discover(&project, &settings).unwrap();
        let unity = tools.iter().find(|tool| tool.kind == Kind::Unity).unwrap();
        let plan = prepare(&project, unity, "").unwrap();
        revalidate(&plan, &settings, "").unwrap();
        let lock = project.join("Temp/UnityLockfile");
        fs::create_dir(project.join("Temp")).unwrap();
        fs::write(&lock, "held").unwrap();
        assert!(revalidate(&plan, &settings, "").is_err());
        fs::remove_file(lock).unwrap();
        let args = arguments(&project, installed).unwrap();
        assert_eq!(
            args,
            [
                "-projectPath",
                project.canonicalize().unwrap().to_str().unwrap()
            ]
        );
        fs::write(
            project.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.3.1f1\n",
        )
        .unwrap();
        assert!(arguments(&project, installed).is_err());
        assert!(revalidate(&plan, &settings, "").is_err());
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn version_requires_one_direct_file_and_no_active_editor() {
        let base = std::env::temp_dir().join(format!("kw-unity-{}", std::process::id()));
        let root = base.join("project");
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        let file = root.join("ProjectSettings/ProjectVersion.txt");
        fs::write(
            &file,
            "m_EditorVersion: 6000.2.1f1\nm_EditorVersionWithRevision: 6000.2.1f1\n",
        )
        .unwrap();
        assert_eq!(version(&root).unwrap(), "6000.2.1f1");
        fs::create_dir(root.join("Temp")).unwrap();
        fs::write(root.join("Temp/UnityLockfile"), "").unwrap();
        assert!(version(&root).is_err());
        fs::remove_file(root.join("Temp/UnityLockfile")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            fs::remove_dir(root.join("Temp")).unwrap();
            symlink(&base, root.join("Temp")).unwrap();
            assert!(version(&root).is_err());
            fs::remove_file(root.join("Temp")).unwrap();
            let file_copy = base.join("copy.txt");
            fs::copy(&file, &file_copy).unwrap();
            fs::remove_file(&file).unwrap();
            symlink(&file_copy, &file).unwrap();
            assert!(version(&root).is_err());
            fs::remove_file(&file).unwrap();
        }

        for bad in [
            "../other",
            "6000/2",
            "6000 2",
            "",
            ".hidden",
            "abc",
            "6000.1.2",
            "6000.1.2f",
        ] {
            fs::write(&file, format!("m_EditorVersion: {bad}\n")).unwrap();
            assert!(version(&root).is_err(), "{bad}");
        }
        fs::write(
            &file,
            "m_EditorVersion: 1.2.3f1\nm_EditorVersion: 2.0.0f1\n",
        )
        .unwrap();
        assert!(version(&root).is_err());
        fs::remove_dir_all(base).unwrap();
    }
}
