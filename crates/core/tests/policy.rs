use kitweft_core::usage::project_id;
use std::{fs, process::Command};

#[test]
fn cli_validation_never_runs_and_workspace_blocks_are_checked_before_spawn() {
    let root = std::env::temp_dir().join(format!(
        "kw-rules-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let home = root.join("home");
    let settings = home.join(".kitweft/policies");
    fs::create_dir_all(&settings).unwrap();
    let home = home.canonicalize().unwrap();
    let work = root.join("workspace");
    fs::create_dir(&work).unwrap();
    let work = work.canonicalize().unwrap();
    let policy = settings.join(format!("{}.json", project_id(&work)));
    let marker = work.join("marker");
    let file = work.join("workflow.json");
    fs::write(
        &file,
        r#"{"tasks":[{"id":"guarded","command":"echo allowed > marker"}]}"#,
    )
    .unwrap();
    let run = |apply: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kitweft-flow"));
        cmd.current_dir(&work)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .arg("--root")
            .arg(&work)
            .arg("--file")
            .arg(&file);
        if apply {
            cmd.arg("--run");
        }
        cmd.output().unwrap()
    };
    assert!(run(false).status.success());
    assert!(!home.join(".kitweft/usage.sqlite").exists());
    assert!(!marker.exists());
    for key in ["shell", "workflow"] {
        fs::write(
            &policy,
            serde_json::json!({"version":1,"root":work,"blocked":[key]}).to_string(),
        )
        .unwrap();
        assert!(!run(true).status.success());
        assert!(!marker.exists());
    }
    fs::write(&policy, b"not valid").unwrap();
    assert!(!run(true).status.success());
    assert!(!marker.exists());
    fs::remove_file(policy).unwrap();
    let result = run(true);
    assert!(result.status.success());
    let stdout = String::from_utf8(result.stdout).unwrap();
    let label = stdout
        .lines()
        .find(|line| line.starts_with("flow:"))
        .unwrap();
    assert!(label[5..].parse::<i64>().is_ok());
    assert!(String::from_utf8(result.stderr).unwrap().contains(label));
    assert!(stdout.contains("Step 1 · attempt 1"));
    assert!(home.join(".kitweft/usage.sqlite").is_file());
    assert_eq!(fs::read_to_string(marker).unwrap().trim(), "allowed");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn task_note_authority_is_checked_again_before_launch() {
    use kitweft_core::{
        memory::{self, Note},
        mission::{Engine, Mission},
    };
    const CHILD: &str = "KITWEFT_NOTE_TEST_ROOT";
    if std::env::var_os(CHILD).is_none() {
        let root = std::env::temp_dir().join(format!("kw-role-note-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let home = root.join("home");
        fs::create_dir_all(home.join(".kitweft/policies")).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .current_dir(&root)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .args([
                "--exact",
                "task_note_authority_is_checked_again_before_launch",
            ])
            .output()
            .unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    };
    let work = std::env::current_dir().unwrap().canonicalize().unwrap();
    assert!(work.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    assert!(
        work.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("kw-role-note-")
    );
    let policy = work
        .join("home/.kitweft/policies")
        .join(format!("{}.json", project_id(&work)));
    let note = Note {
        scope: "task/demo".into(),
        title: "Title".into(),
        source: "test".into(),
        summary: "approved summary".into(),
    };
    memory::add(&work, &note.scope, note.clone()).unwrap();
    let mut m = Mission::new(&work, "Review").unwrap();
    m.add("Reviewer", "Check", Engine::Codex, vec![]).unwrap();
    let mut other = note.clone();
    other.scope = "project".into();
    memory::add(&work, "project", other.clone()).unwrap();
    assert!(m.attach_note(0, Some(other)).is_err());
    m.attach_note(0, Some(note.clone())).unwrap();
    assert!(m.add("Other", "Read", Engine::Codex, vec![0]).is_err());
    let prompt = m.preview(0).unwrap();
    assert!(prompt.contains("approved summary"));
    for key in [
        "role/memory",
        "role/transfer",
        "user/memory",
        "user/transfer",
        "memory",
        "transfer",
    ] {
        fs::write(
            &policy,
            serde_json::json!({"version":1,"root":work,"blocked":[key]}).to_string(),
        )
        .unwrap();
        assert!(m.preview(0).is_err(), "{key}");
        if key.starts_with("role/") {
            assert!(memory::handoff(&work, &note).is_ok());
        }
    }
    fs::remove_file(policy).unwrap();
    assert_eq!(m.preview(0).unwrap(), prompt);
    fs::remove_dir_all(work.join("home/.kitweft/memory")).unwrap();
    assert!(m.preview(0).is_err());
    m.attach_note(0, None).unwrap();
    assert!(!m.preview(0).unwrap().contains("approved summary"));
    use kitweft_core::inventory::{Kind, Library, Package};
    let lib = Library::local(&work).unwrap();
    let mut package = Package {
        kind: Kind::Skill,
        name: "review".into(),
        version: "1".into(),
        role: Some("Reviewer".into()),
        source: "fixture".into(),
        current: true,
    };
    let file = work.join("local.md");
    fs::write(&file, "Review UTF-8").unwrap();
    lib.install(&package, &file, "Review UTF-8").unwrap();
    lib.select(&package.kind, &package.name, package.role.as_deref(), "1")
        .unwrap();
    let mut other = package.clone();
    other.role = Some("Designer".into());
    assert!(m.change_packages(0, Some(&other)).is_err());
    m.change_packages(0, Some(&package)).unwrap();
    let approved = m.preview(0).unwrap();
    assert!(approved.contains("Review UTF-8"));
    package.version = "2".into();
    fs::write(&file, "Review paths").unwrap();
    lib.install(&package, &file, "Review paths").unwrap();
    lib.select(&package.kind, &package.name, package.role.as_deref(), "2")
        .unwrap();
    assert!(m.preview(0).is_err());

    m.change_packages(0, Some(&package)).unwrap();
    assert_eq!(m.tasks[0].profile.skills.len(), 1);
    assert!(m.preview(0).unwrap().contains("Review paths"));
    assert!(m.launch(0, Engine::Codex, &approved).is_err());
    check_delegation_policy(&work);
    check_shared_write_policy(&work);
}

fn check_shared_write_policy(work: &std::path::Path) {
    use kitweft_core::{
        policy::{Action, Actor, Rules},
        shared::{Exchange, LiveSession, SyncResult},
    };
    let project = work.join("editing");
    let folder = work.join("shared");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&folder).unwrap();
    let file = std::path::Path::new("note.md");
    fs::write(project.join(file), "mine").unwrap();
    fs::write(folder.join(file), "shared").unwrap();
    let review = Exchange::preview(&project, &folder, file).unwrap();
    let active = LiveSession::join(&review, true).unwrap();
    for action in [Action::SharedWrite, Action::Transfer] {
        let blocked = Rules::load(&project)
            .unwrap()
            .toggle_for(Actor::User, action)
            .unwrap();
        assert!(review.apply(true).is_err());
        assert!(LiveSession::join(&review, true).is_err());
        let reader = LiveSession::join(&review, false).unwrap();
        assert!(matches!(
            reader.sync("shared").unwrap(),
            SyncResult::Synced(_)
        ));
        assert!(active.sync("new draft").is_err());
        assert_eq!(fs::read_to_string(folder.join(file)).unwrap(), "shared");
        blocked.toggle_for(Actor::User, action).unwrap();
    }
    assert!(matches!(
        active.sync("new draft").unwrap(),
        SyncResult::Synced(_)
    ));
    assert_eq!(fs::read_to_string(project.join(file)).unwrap(), "mine");
    assert_eq!(fs::read_to_string(folder.join(file)).unwrap(), "new draft");
}
// Run inside the existing child process with its disposable HOME and policy directory.
fn check_delegation_policy(work: &std::path::Path) {
    use kitweft_core::{
        mission::{Engine, Mission},
        policy::{self, Action, Actor, Rules},
        worktrees,
    };
    let root = work.join("delegation");
    fs::create_dir(&root).unwrap();
    for args in [
        &["init", "-q", "--template="][..],
        &["commit", "--allow-empty", "-qm", "base"],
    ] {
        assert!(
            Command::new("git")
                .current_dir(&root)
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@local.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=disabled-hooks"
                ])
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let target = worktrees::create(&root, "isolated").unwrap();
    let mut mission = Mission::new(&root, "Review only").unwrap();
    mission
        .add("Developer", "Inspect", Engine::Codex, vec![])
        .unwrap();
    mission
        .add("Reviewer", "Read", Engine::Codex, vec![])
        .unwrap();
    mission.assign_worktree(0, Some(&target)).unwrap();
    let before = mission.preview(0).unwrap();
    for path in [&root, &target] {
        let blocked = Rules::load(path)
            .unwrap()
            .toggle_for(Actor::Role, Action::DelegatedEdit)
            .unwrap();
        assert!(policy::check(&target, Action::DelegatedEdit).is_err());
        policy::check(&target, Action::AgentWrite).unwrap();
        assert!(mission.preview(0).is_err());
        assert!(mission.preview(1).unwrap().contains("advisory mode"));
        assert_eq!(mission.running(), 0);
        blocked
            .toggle_for(Actor::Role, Action::DelegatedEdit)
            .unwrap();
        assert_eq!(mission.preview(0).unwrap(), before);
    }
    let blocked = Rules::load(&root)
        .unwrap()
        .toggle_for(Actor::User, Action::AgentWrite)
        .unwrap();
    assert!(mission.preview(0).is_err());
    blocked.toggle_for(Actor::User, Action::AgentWrite).unwrap();
    mission.assign_worktree(0, None).unwrap();
    let blocked = Rules::load(&root)
        .unwrap()
        .toggle(Action::DelegatedEdit)
        .unwrap();
    assert!(mission.assign_worktree(0, Some(&target)).is_err());
    blocked.toggle(Action::DelegatedEdit).unwrap();
    worktrees::remove(&root, &target).unwrap();
}

#[cfg(unix)]
#[test]
fn interactive_approval_uses_real_pty_and_exact_response() {
    use kitweft_core::terminal::Terminal;
    use std::{
        io::Write,
        process::Stdio,
        time::{Duration, Instant},
    };
    let dir = std::env::temp_dir().join(format!(
        "kw-approval-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let file = root.join("workflow.json");
    let marker = root.join("ran");
    fs::write(&file,r#"{"tasks":[{"id":"prepare","command":"echo preparing >> starts"},{"id":"confirm","command":"echo approved > ran","manual":true,"needs":["prepare"]}]}"#).unwrap();
    let exe = env!("CARGO_BIN_EXE_kitweft-flow");
    std::os::unix::fs::symlink(exe, root.join("flow")).unwrap();
    for interactive in [true, false] {
        let mut cmd = Command::new(exe);
        cmd.current_dir(&root)
            .env("HOME", &root)
            .arg("--root")
            .arg(&root)
            .arg("--file")
            .arg(&file)
            .arg("--run")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if interactive {
            cmd.arg("--interactive").stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd.spawn().unwrap();
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(b"resume confirm\n");
        }
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert_eq!(status.code(), Some(if interactive { 2 } else { 3 }));
                break;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("workflow timeout");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!marker.exists());
        if interactive {
            assert!(!root.join("starts").exists());
        }
    }
    for early in [Some(&b"resume confirm\n"[..]), Some(&b"\xff\n"[..]), None] {
        let mut term=Terminal::service(&root,160,24,"HOME=$PWD exec ./flow --file \"$PWD/workflow.json\" --root \"$PWD\" --run --interactive").unwrap();
        if let Some(reply) = early {
            term.write(reply).unwrap();
        }
        let mut bytes = Vec::new();
        let mut prompted = false;
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            bytes.extend(term.read_available().unwrap());
            let text = String::from_utf8_lossy(&bytes);
            if !prompted && text.contains("Any other input cancels") {
                assert!(text.find("Passed").unwrap() < text.find("Type resume").unwrap());
                prompted = true;
                if early.is_none() {
                    let code = text
                        .split_once("Type resume confirm ")
                        .unwrap()
                        .1
                        .split_whitespace()
                        .next()
                        .unwrap();
                    assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
                    term.write(format!("resume confirm {code}\n").as_bytes())
                        .unwrap();
                }
            }
            if let Some(status) = term.try_wait().unwrap() {
                bytes.extend(term.read_available().unwrap());
                assert_eq!(status.code(), Some(if early.is_none() { 0 } else { 1 }));
                break;
            }
            assert!(Instant::now() < until, "approval timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = String::from_utf8_lossy(&bytes);
        assert!(
            output.contains("Any other input cancels")
                && output.contains("Passed")
                && !output.contains("preparing"),
            "{output}"
        );
        assert_eq!(marker.exists(), early.is_none());
    }
    assert_eq!(
        fs::read_to_string(root.join("starts"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        vec!["preparing"; 4]
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn login_runs_only_the_confirmed_profile_in_a_disposable_home() {
    use kitweft_core::{
        profiles::{Store, login::Review},
        session::ServiceGuard,
    };
    let exe = std::env::current_exe().unwrap();
    let path = exe.parent().unwrap();
    if exe.file_name().unwrap() != "isolated-login-test" {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kitweft-login-fixture-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let fixture = root.join("isolated-login-test");
        fs::copy(&exe, &fixture).unwrap();
        fs::copy(
            env!("CARGO_BIN_EXE_kitweft-supervise"),
            root.join("kitweft-supervise"),
        )
        .unwrap();
        let home = root.join("home");
        fs::create_dir(&home).unwrap();
        let out = Command::new(&fixture)
            .args([
                "--exact",
                "login_runs_only_the_confirmed_profile_in_a_disposable_home",
            ])
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .current_dir(&root)
            .output()
            .unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{out:?}"
        );
        return;
    }
    let home = path.join("home");
    assert!(path.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    assert!(
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("kitweft-login-fixture-")
    );
    assert_eq!(std::env::var_os("HOME").unwrap(), home);
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").unwrap(),
        home.join(".config")
    );
    assert_eq!(home.canonicalize().unwrap(), home);
    let project = path.join("project");
    fs::create_dir(&project).unwrap();
    let store = Store::open(&project).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    store
        .save("demo", "echo started >> marker", Some(port))
        .unwrap();
    let profile = store.get("demo").unwrap();
    let plan = Review::prepare(&profile, 0, 0).unwrap();
    assert!(!plan.removing());
    assert!(plan.apply(&profile, 1, 0).is_err());
    plan.apply(&profile, 0, 0).unwrap();
    assert!(plan.apply(&profile, 0, 0).is_err());
    let marker = project.join("marker");
    assert!(!marker.exists());
    let folder = if cfg!(target_os = "macos") {
        home.join("Library/LaunchAgents")
    } else {
        home.join(".config/autostart")
    };
    let entry = fs::read_dir(folder)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let content = fs::read_to_string(&entry).unwrap();
    assert!(!content.contains("marker"));
    let token = content
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.'))
        .find(|v| v.contains(".demo.") && v.split('.').count() == 5)
        .unwrap();
    let launch = || {
        Command::new(path.join("kitweft-supervise"))
            .args(["--login-profile", token])
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(!launch(), "busy port must block");
    drop(listener);
    let guard = ServiceGuard::acquire(&project, &profile.command).unwrap();
    assert!(!launch(), "duplicate service must block");
    drop(guard);
    let rules = kitweft_core::policy::Rules::load(&project)
        .unwrap()
        .toggle(kitweft_core::policy::Action::Workflow)
        .unwrap();
    assert!(!launch(), "withdrawn startup permission must block");
    rules
        .toggle(kitweft_core::policy::Action::Workflow)
        .unwrap();
    assert!(!marker.exists());
    assert!(launch());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "started\n");
    let disable = Review::prepare(&profile, 0, 0).unwrap();
    assert!(disable.removing());
    let profile_file = home
        .join(".kitweft/service-profiles")
        .join(format!("{:016x}", project_id(&project) as u64))
        .join("demo.json");
    fs::remove_file(profile_file).unwrap();
    assert!(!launch());
    let orphan = Review::removal(&project, "demo").unwrap();
    assert_eq!(orphan, disable);
    assert!(orphan.remove(&project, "other").is_err());
    orphan.remove(&project, "demo").unwrap();
    assert!(!entry.exists());
    assert!(!launch());
    assert_eq!(fs::read_to_string(marker).unwrap(), "started\n");
}

#[cfg(any(unix, windows))]
#[test]
fn shell_revocation_rejects_input_and_does_not_replay_queued_commands() {
    use kitweft_core::{
        policy::{Action, Rules},
        terminal::Terminal,
    };
    use std::time::{Duration, Instant};
    const CHILD: &str = "KITWEFT_SHELL_POLICY_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let root = std::env::temp_dir().join(format!("kw-shell-policy-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let home = root.join("home");
        fs::create_dir(&home).unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .current_dir(&root)
            .args([
                "--exact",
                "shell_revocation_rejects_input_and_does_not_replay_queued_commands",
                "--nocapture",
            ])
            .output()
            .unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let root = std::env::current_dir().unwrap().canonicalize().unwrap();
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("kw-shell-policy-")
    );
    let mut shell = Terminal::open(&root, 90, 24).unwrap();
    // The PTY can accept input before an interactive shell has installed its signal handlers.
    #[cfg(windows)]
    {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut bytes = 0;
        loop {
            let frame = shell.read_available().unwrap();
            bytes += frame.len();
            if frame.contains(&b'>') {
                break;
            }
            if let Some(status) = shell.try_wait().unwrap() {
                panic!("cmd exited before producing a prompt: {status}, {bytes} bytes");
            }
            assert!(Instant::now() < deadline, "no cmd prompt in {bytes} bytes");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    shell.write(b"echo ready > ready.txt\n").unwrap();
    let ready = Instant::now() + Duration::from_secs(6);
    while !root.join("ready.txt").is_file() {
        shell.read_available().unwrap();
        assert!(Instant::now() < ready, "shell did not become ready");
        std::thread::sleep(Duration::from_millis(10));
    }
    #[cfg(unix)]
    shell.write(b"echo queued > queued.txt\n").unwrap();
    let denied = Rules::load(&root).unwrap().toggle(Action::Shell).unwrap();
    #[cfg(unix)]
    assert_eq!(
        shell.read_available().unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        shell
            .write(b"echo denied > denied.txt\n")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        shell
            .write(b"\x03echo denied > denied.txt\n")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    #[cfg(unix)]
    {
        shell.write(&[3]).unwrap();
        shell.read_available().unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
    denied.toggle(Action::Shell).unwrap();
    shell.write(b"echo allowed > allowed.txt\n").unwrap();
    let until = Instant::now() + Duration::from_secs(6);
    while !root.join("allowed.txt").is_file() {
        shell.read_available().unwrap();
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!root.join("queued.txt").exists() && !root.join("denied.txt").exists());
    shell.stop().unwrap();
}

#[test]
fn editor_permissions_cover_open_buffers_and_indexed_results() {
    use kitweft_core::{
        document::Document,
        large_file::LargeFile,
        policy::{Action, Actor, Rules},
        search::{self, Replacement},
        search_index,
    };
    const CHILD: &str = "KITWEFT_EDITOR_POLICY_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let root = std::env::temp_dir().join(format!("kw-editor-policy-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let home = root.join("home");
        let work = root.join("work");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&work).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .current_dir(&work)
            .env(CHILD, "1")
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .args([
                "--exact",
                "editor_permissions_cover_open_buffers_and_indexed_results",
                "--nocapture",
            ])
            .output()
            .unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let root = std::env::current_dir().unwrap().canonicalize().unwrap();
    assert!(
        root.parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("kw-editor-policy-")
    );
    let file = root.join("review.txt");
    let content = format!("original 한글\n{}", "line\n".repeat(16000));
    fs::write(&file, &content).unwrap();
    let db = search_index::local_path(&root).unwrap();
    search_index::update(&root, &db).unwrap();
    search_index::query(&root, &db, "original", false).unwrap();
    let mut doc = Document::open(&root, &file).unwrap();
    let mut large = LargeFile::open(&root, &file).unwrap();
    let chunk = large.window().text.clone();
    let replacement = Replacement::preview(&root, &file, &content, "original", "changed").unwrap();
    let rules = Rules::load(&root)
        .unwrap()
        .toggle_for(Actor::User, Action::EditorWrite)
        .unwrap();
    assert!(Document::open(&root, &file).is_ok());
    assert_eq!(
        doc.save("changed").unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(replacement.apply().is_err());
    assert!(large.replace_chunk(&chunk, "changed").is_err());
    assert_eq!(doc.text(), content);
    assert_eq!(fs::read_to_string(&file).unwrap(), content);
    let rules = rules
        .toggle_for(Actor::User, Action::EditorWrite)
        .unwrap()
        .toggle(Action::EditorRead)
        .unwrap();
    assert!(Document::open(&root, &file).is_err());
    assert!(LargeFile::open(&root, &file).is_err());
    assert!(large.next_window().is_err());
    assert!(doc.save("changed").is_err());
    assert!(search::search(&root, "original").is_err());
    assert!(search_index::update(&root, &db).is_err());
    assert!(search_index::query(&root, &db, "original", false).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), content);
    rules.toggle(Action::EditorRead).unwrap();
    assert!(large.next_window().unwrap());
    doc.save("recovered").unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "recovered");
}
