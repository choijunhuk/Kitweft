use std::fs;
use std::io;
use std::io::Read;
use std::path::{Path, PathBuf};

const GENERATED: &[&str] = &[
    ".git",
    ".omx",
    ".DS_Store",
    "__pycache__",
    ".next",
    ".venv",
    "Library",
    "node_modules",
    "target",
];

/// Immediate, visible children of a directory, with directories first.
pub fn entries(root: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(listing(root)?.paths)
}

/// Directories precede files so a render can use the scan's type information.
#[derive(Default)]
pub struct Listing {
    pub paths: Vec<PathBuf>,
    pub directories: usize,
}
pub fn listing(root: &Path) -> io::Result<Listing> {
    let root = root.canonicalize()?;
    let mut children = Vec::new();
    for item in fs::read_dir(root)? {
        let item = item?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        if GENERATED.contains(&name.as_ref()) {
            continue;
        }
        let kind = item.file_type()?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() || kind.is_file() {
            children.push((kind.is_dir(), item.path()));
        }
    }
    children.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| {
            a.1.file_name()
                .unwrap_or_default()
                .cmp(b.1.file_name().unwrap_or_default())
        })
    });
    let directories = children.partition_point(|(directory, _)| *directory);
    Ok(Listing {
        paths: children.into_iter().map(|(_, path)| path).collect(),
        directories,
    })
}

/// A brief label based solely on local metadata.
pub fn describe(root: &Path) -> String {
    describe_directory(root, None)
}

pub(crate) fn describe_directory(root: &Path, children: Option<&[PathBuf]>) -> String {
    let present = |name: &str| {
        children.is_none_or(|paths| {
            paths
                .iter()
                .any(|p| p.file_name().is_some_and(|n| n == name))
        }) && root.join(name).symlink_metadata().is_ok_and(|m| {
            if matches!(name, "ProjectSettings" | "src-tauri") {
                m.is_dir()
            } else {
                m.is_file()
            }
        })
    };
    let mut labels = Vec::new();
    let git = root.join(".git");
    if git.is_file() {
        let marker = small_file(&git).unwrap_or_default().replace('\\', "/");
        let path = marker.trim().strip_prefix("gitdir: ").unwrap_or_default();
        labels.push(if path.contains("/worktrees/") {
            "Git worktree"
        } else if path.contains("/modules/") {
            "Git submodule"
        } else {
            "Git repository"
        });
    } else if git.is_dir() {
        labels.push("Git repository");
    }

    for (marker, label) in [
        ("Cargo.toml", "Rust"),
        ("package.json", "Node.js"),
        ("pyproject.toml", "Python"),
        ("requirements.txt", "Python"),
        ("tsconfig.json", "TypeScript"),
        ("Package.swift", "Swift"),
        ("main.tf", "Terraform"),
        ("Chart.yaml", "Helm"),
        ("go.mod", "Go"),
        ("project.godot", "Godot"),
        ("ProjectSettings", "Unity"),
        ("Dockerfile", "Docker"),
        ("docker-compose.yml", "Docker"),
        ("compose.yaml", "Docker"),
        ("compose.yml", "Docker"),
        ("docker-compose.yaml", "Docker"),
    ] {
        if present(marker) && !labels.contains(&label) {
            labels.push(label);
        }
    }
    if present("package.json")
        && let Some(package) = small_file(&root.join("package.json"))
        && let Ok(value) =
            serde_json::from_str::<serde_json::Value>(package.trim_start_matches('\u{feff}'))
    {
        let dependency = |name: &str| {
            ["dependencies", "devDependencies"]
                .iter()
                .any(|key| value.get(key).and_then(|v| v.get(name)).is_some())
        };
        if dependency("next") {
            labels.push("Next.js");
        }
        if dependency("@tauri-apps/api") {
            labels.push("Tauri");
        }
        for (name, label) in [
            ("react-native", "React Native"),
            ("electron", "Electron"),
            ("express", "Express"),
            ("vue", "Vue"),
            ("@angular/core", "Angular"),
        ] {
            if dependency(name) {
                labels.push(label);
            }
        }
        if [
            "openai",
            "@anthropic-ai/sdk",
            "@google/genai",
            "@huggingface/transformers",
            "@tensorflow/tfjs",
        ]
        .into_iter()
        .any(dependency)
        {
            labels.push("AI");
        }
    }
    if present("requirements.txt")
        && let Some(contents) = small_file(&root.join("requirements.txt"))
    {
        for (name, label) in [
            ("fastapi", "FastAPI"),
            ("django", "Django"),
            ("torch", "PyTorch"),
            ("tensorflow", "TensorFlow"),
            ("openai", "AI"),
            ("anthropic", "AI"),
            ("transformers", "AI"),
        ] {
            if !labels.contains(&label)
                && contents.lines().any(|line| {
                    let token = line
                        .trim_start()
                        .split(['[', '<', '>', '=', '!', '~', ';', ' ', '\t', '@'])
                        .next()
                        .unwrap_or_default();
                    token.eq_ignore_ascii_case(name)
                })
            {
                labels.push(label);
            }
        }
    }
    if present("src-tauri")
        && root
            .join("src-tauri/tauri.conf.json")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
        && !labels.contains(&"Tauri")
    {
        labels.push("Tauri");
    }
    if present("pubspec.yaml")
        && let Some(pubspec) = small_file(&root.join("pubspec.yaml"))
        && pubspec.lines().any(|line| line.trim() == "flutter:")
    {
        labels.push("Flutter");
    }
    if ["pom.xml", "build.gradle", "build.gradle.kts"]
        .iter()
        .filter(|name| present(name))
        .filter_map(|name| small_file(&root.join(name)))
        .any(|content| {
            content.contains("spring-boot") || content.contains("org.springframework.boot")
        })
    {
        labels.push("Spring Boot");
    }
    let unreal = |p: &Path| {
        p.extension().is_some_and(|ext| ext == "uproject")
            && p.symlink_metadata().is_ok_and(|m| m.is_file())
    };
    if children.map_or_else(
        || {
            fs::read_dir(root).is_ok_and(|items| {
                items
                    .take(1024)
                    .flatten()
                    .any(|entry| unreal(&entry.path()))
            })
        },
        |paths| paths.iter().any(|p| unreal(p)),
    ) {
        labels.push("Unreal");
    }
    if labels.is_empty() {
        "Folder".into()
    } else {
        labels.join(" · ")
    }
}

fn small_file(path: &Path) -> Option<String> {
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 256 * 1024 {
        return None;
    }
    let mut content = String::new();
    fs::File::open(path)
        .ok()?
        .take(256 * 1024 + 1)
        .read_to_string(&mut content)
        .ok()?;
    Some(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn lists_only_immediate_non_generated_children_in_directory_order() {
        let root = std::env::temp_dir().join(format!(
            "kitweft-project-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("node_modules")).unwrap();
        fs::create_dir(root.join("dir")).unwrap();
        fs::write(root.join("file"), "").unwrap();
        fs::write(root.join(".hidden"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("dir"), root.join("link")).unwrap();

        let snapshot = listing(&root).unwrap();
        assert_eq!(snapshot.directories, 1);
        let found = entries(&root).unwrap();
        assert_eq!(snapshot.paths, found);
        let root = root.canonicalize().unwrap();
        assert_eq!(
            found,
            vec![root.join("dir"), root.join(".hidden"), root.join("file")]
        );

        fs::write(root.join(".git"), "gitdir: ../.git/worktrees/dir").unwrap();
        fs::write(root.join("Cargo.toml"), "").unwrap();
        assert_eq!(describe(&root), "Git worktree · Rust");
        fs::write(root.join(".git"), "gitdir: ../.git/modules/lib").unwrap();
        assert_eq!(describe(&root), "Git submodule · Rust");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stack_hints_match_explicit_dependencies_and_skip_comments() {
        let root = std::env::temp_dir().join(format!("kw-stack-hints-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("pyproject.toml"), "").unwrap();
        fs::write(
            root.join("requirements.txt"),
            "# django\nTorchVision\nFastAPI[standard]>=0.1\nTRANSFORMERS==4\nopenai\n",
        )
        .unwrap();
        fs::write(root.join("package.json"),r#"{"dependencies":{"react-native":"1","openai":"1"},"devDependencies":{"electron":"1"}}"#).unwrap();
        fs::create_dir(root.join("Cargo.toml")).unwrap();
        fs::write(root.join("ProjectSettings"), "").unwrap();
        let label = describe(&root);
        assert_eq!(
            label,
            "Node.js · Python · React Native · Electron · AI · FastAPI"
        );
        assert_eq!(
            describe_directory(&root, Some(&entries(&root).unwrap())),
            label
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn describes_multiple_stacks_from_bounded_local_manifests() {
        let root = std::env::temp_dir().join(format!("kitweft-stacks-{}", std::process::id()));
        fs::create_dir_all(root.join("src-tauri")).unwrap();
        for name in ["compose.yml", "docker-compose.yaml"] {
            fs::write(root.join(name), "").unwrap();
            assert_eq!(describe(&root), "Docker");
            fs::remove_file(root.join(name)).unwrap();
        }
        fs::write(
            root.join("package.json"),
            concat!(
                "\u{feff}",
                r#"{"dependencies":{"next":"15","@tauri-apps/api":"2"}}"#
            ),
        )
        .unwrap();
        fs::write(root.join("src-tauri/tauri.conf.json"), "{}").unwrap();
        fs::write(root.join("pubspec.yaml"), "dependencies:\n  flutter:\n").unwrap();
        fs::write(
            root.join("build.gradle.kts"),
            "id(\"org.springframework.boot\")",
        )
        .unwrap();
        fs::write(root.join("Dockerfile"), "FROM scratch").unwrap();
        fs::write(root.join("game.uproject"), "{}").unwrap();
        assert_eq!(
            describe(&root),
            "Node.js · Docker · Next.js · Tauri · Flutter · Spring Boot · Unreal"
        );
        assert_eq!(
            describe_directory(&root, Some(&entries(&root).unwrap())),
            describe(&root)
        );
        fs::remove_dir_all(root).unwrap();
    }
}
