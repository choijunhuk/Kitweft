#![cfg(unix)]

use kitweft_core::{
    mission::{Engine, Mission, Phase},
    policy::{Action, Actor, Rules},
    usage::Ledger,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::Command,
    time::{Duration, Instant},
};

fn isolated(test: &str) {
    const CHILD: &str = "KITWEFT_MISSION_PROVIDERS_FIXTURE";
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let base = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "kw-mission-provider-{test}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let root = base.join("project");
    let home = base.join("home");
    let bin = base.join("bin");
    fs::create_dir(&base).unwrap();
    fs::create_dir(&root).unwrap();
    fs::create_dir(&home).unwrap();
    fs::create_dir(&bin).unwrap();
    for name in ["opencode", "aider"] {
        let script = format!(
            r#"#!/bin/sh
: > "$HOME/spawned"
set -eu
case " $* " in *" --model "*) ;; *) exit 7 ;; esac
case "$*" in *"Review fixture"*) exit 8 ;; esac
cat >/dev/null
printf '%s\n' "$*" > "$HOME/{name}.args"
"#
        );
        let path = bin.join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .current_dir(&root)
        .env_clear()
        .env(CHILD, "1")
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env(
            "PATH",
            std::env::join_paths([
                bin.as_path(),
                std::path::Path::new("/usr/bin"),
                std::path::Path::new("/bin"),
            ])
            .unwrap(),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    fs::remove_dir_all(base).unwrap();
}

fn workspace() -> std::path::PathBuf {
    let root = std::env::current_dir().unwrap().canonicalize().unwrap();
    assert!(root.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("project")
    );
    assert!(
        root.parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("kw-mission-provider-")
    );
    root
}

fn wait_for_completion(mission: &mut Mission) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while mission.tasks[0].phase == Phase::Running {
        mission.poll();
        assert!(Instant::now() < deadline, "role request did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        mission.tasks[0].phase,
        Phase::Complete,
        "{}",
        mission.tasks[0].result
    );
}

#[test]
fn opencode_role_records_partial_cost_without_leaking_prompt_to_argv() {
    const CHILD: &str = "KITWEFT_MISSION_PROVIDERS_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        isolated("opencode_role_records_partial_cost_without_leaking_prompt_to_argv");
        return;
    }
    let root = workspace();
    let home = root.parent().unwrap().join("home");
    let script = home.parent().unwrap().join("bin/opencode");
    fs::write(&script, r##"#!/bin/sh
: > "$HOME/spawned"
set -eu
case "$*" in *"Review fixture"*) exit 8 ;; esac
cat >/dev/null
printf '%s\n' "$*" > "$HOME/opencode.args"
printf '%s\n' '{"type":"text","part":{"text":"reviewed answer"}}' '{"type":"step_finish","part":{"id":"one","cost":0.25,"tokens":{"input":4,"output":2}}}' '{"type":"step_finish","part":{"id":"two","tokens":{"output":1}}}'
"##).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let mut mission = Mission::new(&root, "Review fixture").unwrap();
    mission
        .add("Reviewer", "Check", Engine::OpenCode, vec![])
        .unwrap();
    mission.tasks[0].profile.model = "demo/model".into();
    let preview = mission.preview(0).unwrap();
    mission.launch(0, Engine::OpenCode, &preview).unwrap();
    wait_for_completion(&mut mission);
    let task = &mission.tasks[0];
    assert_eq!(task.result, "reviewed answer");
    assert_eq!(task.cost, Some(0.25));
    assert!(task.cost_partial);
    assert_eq!(mission.reported_cost(), (1, Some(0.25), true));
    assert_eq!(task.tokens, None);
    assert!(task.run_id.is_some());
    assert!(home.join("spawned").is_file());
    assert_eq!(
        task.last_destination,
        Some((Engine::OpenCode, "demo/model".into()))
    );
    let args = fs::read_to_string(home.join("opencode.args")).unwrap();
    assert!(args.contains("--model demo/model"));
    assert!(!args.contains("Review fixture"));
}

#[test]
fn aider_role_forwards_model_and_keeps_unknown_cost_unknown() {
    const CHILD: &str = "KITWEFT_MISSION_PROVIDERS_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        isolated("aider_role_forwards_model_and_keeps_unknown_cost_unknown");
        return;
    }
    let root = workspace();
    let home = root.parent().unwrap().join("home");
    let script = home.parent().unwrap().join("bin/aider");
    fs::write(
        &script,
        r#"#!/bin/sh
: > "$HOME/spawned"
set -eu
case "$*" in *"Review fixture"*) exit 8 ;; esac
cat >/dev/null
printf '%s\n' "$*" > "$HOME/aider.args"
printf 'reviewed answer\n'
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let mut mission = Mission::new(&root, "Review fixture").unwrap();
    mission
        .add("Reviewer", "Check", Engine::Aider, vec![])
        .unwrap();
    mission.tasks[0].profile.model = "ollama/test:latest".into();
    let preview = mission.preview(0).unwrap();
    mission.launch(0, Engine::Aider, &preview).unwrap();
    wait_for_completion(&mut mission);
    assert_eq!(mission.tasks[0].result, "reviewed answer");
    assert_eq!(mission.tasks[0].cost, None);
    assert_eq!(mission.tasks[0].tokens, None);
    let args = fs::read_to_string(home.join("aider.args")).unwrap();
    assert!(args.contains("ollama/test:latest"));
    assert!(!args.contains("Review fixture"));
}

#[test]
fn role_transfer_denial_blocks_before_spawn() {
    const CHILD: &str = "KITWEFT_MISSION_PROVIDERS_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        isolated("role_transfer_denial_blocks_before_spawn");
        return;
    }
    let root = workspace();
    let home = root.parent().unwrap().join("home");
    let mut mission = Mission::new(&root, "Review fixture").unwrap();
    mission
        .add("Reviewer", "Check", Engine::OpenCode, vec![])
        .unwrap();
    let prompt = mission.preview(0).unwrap();
    let rules = Rules::load(&root)
        .unwrap()
        .toggle_for(Actor::Role, Action::Transfer)
        .unwrap();
    assert_eq!(
        mission
            .launch(0, Engine::OpenCode, &prompt)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(mission.tasks[0].attempts, 0);
    assert!(!home.join("spawned").exists());
    assert!(!home.join("opencode.args").exists());
    rules.toggle_for(Actor::Role, Action::Transfer).unwrap();
}

#[test]
fn recorded_budget_blocks_before_spawn() {
    const CHILD: &str = "KITWEFT_MISSION_PROVIDERS_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        isolated("recorded_budget_blocks_before_spawn");
        return;
    }
    let root = workspace();
    let home = root.parent().unwrap().join("home");
    let mut mission = Mission::new(&root, "Review fixture").unwrap();
    mission
        .add("Reviewer", "Check", Engine::OpenCode, vec![])
        .unwrap();
    let prompt = mission.preview(0).unwrap();
    let db = Ledger::local().unwrap();
    db.set_limits(1, 1).unwrap();
    db.record(
        kitweft_core::usage::project_id(&root),
        kitweft_core::usage::Source::Claude,
        Some(1),
        Some(0.01),
    )
    .unwrap();
    assert!(
        mission
            .launch(0, Engine::OpenCode, &prompt)
            .unwrap_err()
            .to_string()
            .contains("spending limit")
    );
    assert_eq!(mission.tasks[0].attempts, 0);
    assert!(!home.join("spawned").exists());
    assert!(!home.join("opencode.args").exists());
}

#[test]
fn a_failed_attempt_retains_the_actual_destination_after_switch() {
    if std::env::var_os("KITWEFT_MISSION_PROVIDERS_FIXTURE").is_none() {
        isolated("a_failed_attempt_retains_the_actual_destination_after_switch");
        return;
    }
    let root = workspace();
    let mut mission = Mission::new(&root, "Review fixture").unwrap();
    mission
        .add("Reviewer", "Check", Engine::OpenCode, vec![])
        .unwrap();
    let prompt = mission.preview(0).unwrap();
    mission.launch(0, Engine::OpenCode, &prompt).unwrap();
    let timeout = Instant::now() + Duration::from_secs(5);
    while mission.tasks[0].phase == Phase::Running {
        mission.poll();
        assert!(Instant::now() < timeout);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(mission.tasks[0].phase, Phase::Failed);
    assert!(root.parent().unwrap().join("home/spawned").is_file());
    let id = mission.tasks[0].run_id.unwrap();
    mission.switch_engine(0, Engine::Ollama).unwrap();
    assert_eq!(
        mission.tasks[0].last_destination,
        Some((Engine::OpenCode, String::new()))
    );
    assert_eq!(mission.tasks[0].run_id, Some(id));
    assert!(mission.preview(0).is_err());
    assert_eq!(mission.reported_cost(), (1, None, true));
}

#[test]
fn claude_role_rejection_blocks_another_launch_in_the_same_window() {
    if std::env::var_os("KITWEFT_MISSION_PROVIDERS_FIXTURE").is_none() {
        isolated("claude_role_rejection_blocks_another_launch_in_the_same_window");
        return;
    }
    let root = workspace();
    let base = root.parent().unwrap();
    let binary = base.join("bin/claude");
    fs::write(
        &binary,
        r#"#!/bin/sh
cat >/dev/null
echo call >> "$HOME/calls"
echo '{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","utilization":1}}'
echo '{"type":"result","is_error":true,"result":"exhausted"}'
exit 1
"#,
    )
    .unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let mut mission = Mission::new(&root, "Review fixture").unwrap();
    mission
        .add("Reviewer", "Check", Engine::Claude, vec![])
        .unwrap();
    let prompt = mission.preview(0).unwrap();
    mission.launch(0, Engine::Claude, &prompt).unwrap();
    let deadline = Instant::now() + Duration::from_secs(6);
    while mission.tasks[0].phase == Phase::Running {
        mission.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(mission.tasks[0].phase, Phase::Failed);
    let mut next = Mission::new(&root, "Second plan").unwrap();
    next.claude_quota = mission.claude_quota.clone();
    next.add("Designer", "Check layout", Engine::Claude, vec![])
        .unwrap();
    let prompt = next.preview(0).unwrap();
    let err = next.launch(0, Engine::Claude, &prompt).unwrap_err();
    assert!(err.to_string().contains("recently rejected"), "{err}");
    assert_eq!(next.tasks[0].phase, Phase::Ready);
    assert_eq!(
        fs::read_to_string(base.join("home/calls")).unwrap(),
        "call\n"
    );
}
