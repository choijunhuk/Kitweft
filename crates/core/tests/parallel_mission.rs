use kitweft_core::{
    mission::{Engine, Mission, Phase},
    usage::Ledger,
};
use std::{
    env, fs,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

#[test]
fn parallel_providers_isolate_failure_and_require_review_before_join() {
    const CHILD: &str = "KITWEFT_PARALLEL_MISSION_CHILD";
    let exe = env::current_exe().unwrap();
    if env::var_os(CHILD).is_none() {
        let base = env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-parallel-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let home = base.join("home");
        let bin = base.join("bin");
        let root = base.join("project");
        for dir in [&home, &bin, &root] {
            fs::create_dir(dir).unwrap();
        }
        let tool = |name: &str| bin.join(format!("{name}{}", env::consts::EXE_SUFFIX));
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/parallel_provider.rs");
        assert!(
            Command::new("rustc")
                .args(["--edition=2024", "-o"])
                .arg(tool("opencode"))
                .arg(fixture)
                .status()
                .unwrap()
                .success()
        );
        fs::copy(tool("opencode"), tool("gemini")).unwrap();
        let mut cmd = Command::new(exe);
        cmd.env_clear()
            .current_dir(&root)
            .env(CHILD, &base)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("PATH", &bin)
            .env("TMP", &base)
            .env("TEMP", &base)
            .env("TMPDIR", &base);
        if let Some(system) = env::var_os("SystemRoot") {
            cmd.env("SystemRoot", system);
        }
        let result = cmd.output().unwrap();
        fs::remove_dir_all(base).unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let base = PathBuf::from(env::var_os(CHILD).unwrap());
    let root = env::current_dir().unwrap().canonicalize().unwrap();
    let home = base.join("home");
    assert!(
        base.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("kw-parallel-")
    );
    assert_eq!(root, base.join("project"));
    assert_eq!(env::var_os("HOME").unwrap(), home.as_os_str());
    assert_eq!(env::var_os("PATH").unwrap(), base.join("bin").as_os_str());
    let mut m = Mission::new(&root, "Parallel fixture").unwrap();
    m.add(
        "Engineer",
        "Inspect implementation",
        Engine::OpenCode,
        vec![],
    )
    .unwrap();
    m.add("Designer", "Check accessibility", Engine::Gemini, vec![])
        .unwrap();
    m.add(
        "Reviewer",
        "Compare both results",
        Engine::Gemini,
        vec![0, 1],
    )
    .unwrap();
    m.add("Independent", "Wait for capacity", Engine::Gemini, vec![])
        .unwrap();
    for i in [0, 1] {
        let prompt = m.preview(i).unwrap();
        m.launch(i, m.tasks[i].engine, &prompt).unwrap();
    }
    assert_eq!(m.running(), 2);
    let extra = m.preview(3).unwrap();
    assert!(
        m.launch(3, Engine::Gemini, &extra)
            .unwrap_err()
            .to_string()
            .contains("Parallel task limit")
    );
    assert_eq!(m.tasks[3].attempts, 0);
    let deadline = Instant::now() + Duration::from_secs(8);
    while !home.join("opencode.calls").exists() || !home.join("gemini.calls").exists() {
        assert!(
            Instant::now() < deadline,
            "both providers must start before either can exit"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(m.preview(2).is_err());
    fs::write(home.join("release"), "").unwrap();
    let drain = |m: &mut Mission| {
        let until = Instant::now() + Duration::from_secs(8);
        while m.running() > 0 {
            m.poll();
            assert!(Instant::now() < until, "provider did not finish");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    drain(&mut m);
    assert_eq!(m.tasks[0].phase, Phase::Failed);
    assert_eq!(m.tasks[1].phase, Phase::Complete);
    assert_eq!(m.tasks[2].phase, Phase::Blocked);
    assert_eq!(m.blockers(2), [0]);
    assert_eq!(m.tasks[3].phase, Phase::Ready);
    assert!(m.preview(2).is_err());
    assert_eq!(m.reported_cost(), (2, Some(0.125), true));
    assert_eq!(m.tasks[0].tokens, Some(2));
    let retry = m.preview(0).unwrap();
    assert!(m.launch(0, Engine::OpenCode, "stale").is_err());
    fs::write(home.join("retry"), "").unwrap();
    m.launch(0, Engine::OpenCode, &retry).unwrap();
    assert_eq!(m.tasks[2].phase, Phase::Waiting);
    drain(&mut m);
    assert_eq!(m.tasks[2].phase, Phase::Ready);
    assert_eq!(m.tasks[2].attempts, 0);
    let review = m.preview(2).unwrap();
    assert!(review.contains("engineering complete") && review.contains("design complete"));
    assert_eq!(m.reported_cost(), (3, Some(0.375), true));
    assert_eq!(m.tasks[0].cost, Some(0.25));
    let totals = Ledger::local()
        .unwrap()
        .totals(Some(kitweft_core::usage::project_id(&root)), None, true)
        .unwrap();
    assert_eq!(
        (totals.requests, totals.micros, totals.missing_cost),
        (3, 375_000, 1)
    );
    assert_eq!(totals.tokens, 15);
    for (name, count) in [("opencode", 2), ("gemini", 1)] {
        assert_eq!(
            fs::read_to_string(home.join(format!("{name}.calls")))
                .unwrap()
                .lines()
                .count(),
            count
        );
    }
}
