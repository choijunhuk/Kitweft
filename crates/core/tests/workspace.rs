//! Headless acceptance path. Only a temporary repository receives writes.
use kitweft_core::{catalog, document::Document, git, git_actions as actions};
use std::{fs, path::Path, process::Command};

#[cfg(unix)]
fn check_draft_in_terminal(root: &Path, expected: i32, marker: &str) {
    use kitweft_core::{terminal::Terminal, transcript::Transcript};
    use std::time::{Duration, Instant};
    let mut terminal=Terminal::service(root,100,30,
        "if grep -qx 'keep this unstaged' notes.txt; then echo CHECK_PASSED; else echo CHECK_FAILED; exit 7; fi").unwrap();
    let mut output = Transcript::default();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        output.push(&terminal.read_available().unwrap());
        if let Some(status) = terminal.try_wait().unwrap() {
            output.push(&terminal.read_available().unwrap());
            assert_eq!(status.code(), Some(expected));
            assert!(!output.matching_lines(marker).is_empty());
            break;
        }
        assert!(Instant::now() < deadline, "Draft check did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn command(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn open_edit_review_commit_and_reopen() {
    use kitweft_core::{adapters::Provider, inline::Draft, session};
    let root = std::env::temp_dir().join(format!("kitweft-workflow-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    command(&root, &["init", "-q"]);
    for (key, value) in [
        ("user.name", "Kitweft Test"),
        ("user.email", "kitweft@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", ".git/no-hooks"),
        ("core.autocrlf", "false"),
    ] {
        command(&root, &["config", key, value]);
    }
    let file = root.join("notes.txt");
    let base = "first\n1\n2\n3\n4\n5\n6\n7\n8\n9\n10\nlast\n";
    fs::write(&file, base).unwrap();
    command(&root, &["add", "notes.txt"]);
    command(&root, &["commit", "-qm", "Keep test input isolated"]);
    let projects = catalog::scan(&root).unwrap();
    assert_eq!(projects.items[0].path, root);
    let original = command(&root, &["symbolic-ref", "HEAD"]);
    let base_oid = command(&root, &["rev-parse", "HEAD"]);
    actions::create_branch(&root, "review/topic").unwrap();
    assert_eq!(
        command(&root, &["symbolic-ref", "--short", "HEAD"]).trim(),
        "review/topic"
    );
    let mut doc = Document::open(&root, &file).unwrap();
    let mut edited = base.replace("first", "사용자가 선택한 수정");
    doc.save(&edited).unwrap();
    // Exercise the same response boundary without submitting a paid request.
    let start = edited.rfind("last").unwrap();
    for response in [
        r#"{"replacement":"needs correction"}"#,
        r#"{"replacement":"keep this unstaged"}"#,
    ] {
        let draft = Draft::prepare(
            &doc,
            &edited,
            start..edited.len() - 1,
            Provider::Claude,
            "",
            "Correct the final line",
        )
        .unwrap();
        assert!(!draft.prompt.contains("사용자가 선택한 수정"));
        let replacement = draft.replacement(response).unwrap();
        draft.check(&root, &doc, &edited).unwrap();
        edited.replace_range(draft.selection().clone(), &replacement);
        doc.save(&edited).unwrap();
        assert!(draft.check(&root, &doc, &edited).is_err());
        #[cfg(unix)]
        if replacement == "needs correction" {
            check_draft_in_terminal(&root, 7, "CHECK_FAILED");
        } else {
            check_draft_in_terminal(&root, 0, "CHECK_PASSED");
        }
    }
    let path = Path::new("notes.txt");
    let hunks = actions::hunks(&root, path, false).unwrap();
    assert_eq!(hunks.len(), 2);
    actions::apply_hunk(&root, &hunks[0]).unwrap();
    let snapshot = actions::review_index(&root).unwrap();
    assert_eq!(snapshot.staged, [path]);
    let diff = git::staged_diff(&root).unwrap();
    assert!(diff.contains("사용자가 선택한 수정") && !diff.contains("keep this unstaged"));
    let oid = actions::commit_reviewed(&root, &snapshot, "Keep the second change local").unwrap();
    assert_eq!(command(&root, &["rev-parse", "HEAD"]).trim(), oid);
    assert_eq!(
        command(&root, &["symbolic-ref", "--short", "HEAD"]).trim(),
        "review/topic"
    );
    assert_eq!(command(&root, &["rev-parse", original.trim()]), base_oid);
    assert_eq!(command(&root, &["rev-parse", "HEAD^"]), base_oid);
    assert_eq!(
        command(&root, &["show", "HEAD:notes.txt"]),
        base.replace("first", "사용자가 선택한 수정")
    );
    assert!(git::diff(&root).unwrap().contains("keep this unstaged"));
    let state = root.join(".git/kitweft-test-session.json");
    session::bookmark(&state, &root, Some(&file)).unwrap();
    drop(doc);
    let (reopened, document) = session::restore(&state).unwrap();
    assert_eq!(reopened, root);
    let mut doc = Document::open(&reopened, &document.unwrap()).unwrap();
    assert_eq!(doc.text(), edited);
    fs::write(&file, "external edit").unwrap();
    assert!(doc.save("would overwrite").is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "external edit");
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn supervisor_survives_its_launcher_and_rejects_a_stale_stop() {
    use kitweft_core::{background, profiles::Store};
    use std::time::{Duration, Instant};
    const MODE: &str = "KITWEFT_SERVICE_FIXTURE";
    if let Some(mode) = std::env::var_os(MODE) {
        let root = std::env::current_dir().unwrap();
        assert!(root.starts_with(std::env::temp_dir().canonicalize().unwrap()));
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("kw-reconnect-")
        );
        let store = Store::open(&root).unwrap();
        if mode == "start" {
            store
                .save("demo", "printf ready > started; sleep 12", None)
                .unwrap();
            let profile = store.get("demo").unwrap();
            let state = background::start(&profile, 0, 0).unwrap();
            fs::write(root.join("identity"), state.id).unwrap();
        } else {
            let profile = store.get("demo").unwrap();
            let id = fs::read_to_string(root.join("identity")).unwrap();
            let inventory = kitweft_core::supervisor::discover(&root).unwrap();
            assert_eq!(inventory.runs.len(), 1);
            assert_eq!(inventory.runs[0].0.id, id);
            assert_eq!(inventory.runs[0].1, ["demo"]);
            assert!(inventory.runs[0].0.heartbeat_fresh);
            let state = background::status(&profile).unwrap().unwrap();
            assert_eq!(state.id, id);
            assert!(state.running && state.heartbeat_fresh);
            assert!(!background::stop(&profile, "previous").unwrap());
            assert!(background::start(&profile, 0, 0).is_err());
            let deadline = Instant::now() + Duration::from_secs(5);
            while !root.join("started").exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(root.join("started").exists());
            assert!(background::stop(&profile, &id).unwrap());
            let deadline = Instant::now() + Duration::from_secs(6);
            while background::status(&profile)
                .unwrap()
                .is_some_and(|s| s.running)
            {
                assert!(Instant::now() < deadline, "supervisor failed to stop");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "kw-reconnect-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let runner = bin.join("fixture");
    fs::copy(std::env::current_exe().unwrap(), &runner).unwrap();
    fs::copy(
        env!("CARGO_BIN_EXE_kitweft-supervise"),
        bin.join("kitweft-supervise"),
    )
    .unwrap();
    for mode in ["start", "inspect"] {
        let output = Command::new(&runner)
            .current_dir(&root)
            .env("HOME", &root)
            .env("SHELL", "/bin/sh")
            .env(MODE, mode)
            .args([
                "--exact",
                "supervisor_survives_its_launcher_and_rejects_a_stale_stop",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fs::remove_dir_all(root).unwrap();
}
