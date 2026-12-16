use super::{tests::command, *};
#[test]
#[ignore = "requires an explicit local Compose executable and cached alpine:3.20 image"]
fn two_live_compose_projects_keep_resources_separate() {
    use std::time::{Duration, Instant};
    let binary = PathBuf::from(std::env::var_os("KITWEFT_TEST_COMPOSE").unwrap())
        .canonicalize()
        .unwrap();
    let scope = std::env::temp_dir().join(format!("kw-live-compose-{}", std::process::id()));
    fs::create_dir(&scope).unwrap();
    let scope = scope.canonicalize().unwrap();
    let main = scope.join("main");
    fs::create_dir(&main).unwrap();
    command(&main, &["init", "-q"]);
    command(&main, &["config", "user.name", "Kitweft"]);
    command(&main, &["config", "user.email", "fixture@local.invalid"]);
    fs::write(main.join("compose.yaml"),"services:\n  probe:\n    image: alpine:3.20\n    pull_policy: never\n    command: [sleep, '120']\n    environment:\n      FIXTURE: ${COMPOSE_PROJECT_NAME}\nnetworks:\n  default:\n    internal: true\n").unwrap();
    command(&main, &["add", "compose.yaml"]);
    command(
        &main,
        &["-c", "commit.gpgsign=false", "commit", "-qm", "base"],
    );
    let plan = |branch: &str| {
        let tree = create(&main, branch).unwrap();
        prepare_service_with_profile(
            &main,
            &tree,
            &binary,
            &scope.join("settings"),
            IsolationProfile::Compose {
                file: tree.join("compose.yaml"),
            },
        )
        .unwrap()
    };
    let left = plan("left");
    let right = plan("right");
    assert_ne!(left.data, right.data);
    assert_eq!((left.port, right.port), (0, 0));
    let inspect = |p: &ServicePlan, args: &[&str]| {
        let details = p.compose.as_ref().unwrap();
        let mut cmd = Command::new(&binary);
        compose_args(&mut cmd, &details.project, &details.file)
            .args(args)
            .current_dir(&p.tree);
        service_environment(&mut cmd, &p.data, &p.cache, &p.temp, 0, None);
        let output = cmd.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let duplicate = |p: &ServicePlan| {
        prepare_service_with_profile(
            &main,
            &p.tree,
            &binary,
            &scope.join("settings"),
            IsolationProfile::Compose {
                file: p.tree.join("compose.yaml"),
            },
        )
        .unwrap()
    };
    let a = duplicate(&left);
    let b = duplicate(&right);
    let status = ["ps", "--all", "--quiet"];
    assert!(inspect(&a, &status).is_empty() && inspect(&b, &status).is_empty());
    let mut first = left.launch().unwrap();
    let mut second = right.launch().unwrap();
    assert_ne!(first.compose_project(), second.compose_project());
    for (p, service) in [(&a, &mut first), (&b, &mut second)] {
        let limit = Instant::now() + Duration::from_secs(25);
        while inspect(p, &["ps", "--quiet"]).is_empty() {
            assert!(
                service.try_wait().unwrap().is_none(),
                "Compose exited before readiness"
            );
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(150));
        }
        assert_eq!(
            inspect(p, &["exec", "-T", "probe", "printenv", "FIXTURE"]),
            service.compose_project().unwrap()
        );
    }
    assert_ne!(inspect(&a, &status), inspect(&b, &status));
    first.stop().unwrap();
    assert!(inspect(&a, &status).is_empty());
    assert!(!inspect(&b, &["ps", "--quiet"]).is_empty());
    second.stop().unwrap();
    assert!(inspect(&b, &status).is_empty());
    fs::remove_dir_all(scope).unwrap();
}

#[test]
#[ignore = "requires rustc and /usr/bin/sqlite3"]
fn independent_worktrees_bind_ports_and_write_separate_databases() {
    use std::{
        io::Read,
        net::TcpStream,
        time::{Duration, Instant},
    };
    let scope = std::env::temp_dir().join(format!("kw-live-sqlite-{}", std::process::id()));
    fs::create_dir(&scope).unwrap();
    let scope = scope.canonicalize().unwrap();
    let main = scope.join("main");
    fs::create_dir(&main).unwrap();
    command(&main, &["init", "-q"]);
    fs::write(main.join("base"), "example").unwrap();
    command(&main, &["add", "base"]);
    command(
        &main,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@local.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "base",
        ],
    );
    let binary = scope.join("probe");
    let source = scope.join("probe.rs");
    fs::write(&source,r#"
use std::{io::Write,net::TcpListener,env,process::Command,path::PathBuf};
fn main(){
    let port=env::var("KITWEFT_PORT").unwrap().parse::<u16>().unwrap();
    let socket=TcpListener::bind(("127.0.0.1",port)).unwrap();
    assert!(env::var_os("KITWEFT_ISOLATION_SENTINEL").is_none());
    let db=PathBuf::from(env::var_os("KITWEFT_SQLITE_PATH").unwrap());
    assert_eq!(db,PathBuf::from(env::var_os("HOME").unwrap()).join("app.sqlite3"));
    assert!(Command::new("/usr/bin/sqlite3").arg(&db)
        .arg(format!("CREATE TABLE ports(port INTEGER); INSERT INTO ports VALUES ({port});")).status().unwrap().success());
    for connection in socket.incoming(){
        connection.unwrap().write_all(&port.to_be_bytes()).unwrap();
    }
}
"#).unwrap();
    assert!(
        Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .status()
            .unwrap()
            .success()
    );
    let prepare = |name: &str| {
        let tree = create(&main, name).unwrap();
        prepare_service_with_profile(
            &main,
            &tree,
            &binary,
            &scope.join("settings"),
            IsolationProfile::Sqlite,
        )
        .unwrap()
    };
    let a = prepare("left");
    let b = prepare("right");
    assert_ne!(a.port, b.port);
    assert_ne!(a.cache, b.cache);
    assert_ne!(a.temp, b.temp);
    let paths = [a.sqlite.clone().unwrap(), b.sqlite.clone().unwrap()];
    assert_ne!(paths[0], paths[1]);
    let mut first = a.launch().unwrap();
    let mut second = b.launch().unwrap();
    let probe = |service: &mut Service| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline && service.try_wait().unwrap().is_none());
            if let Ok(mut client) = TcpStream::connect(("127.0.0.1", service.port)) {
                client
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = [0; 2];
                client.read_exact(&mut bytes).unwrap();
                assert_eq!(u16::from_be_bytes(bytes), service.port);
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    probe(&mut first);
    probe(&mut second);
    first.stop().unwrap();
    probe(&mut second);
    second.stop().unwrap();
    for (path, port) in paths.iter().zip([first.port, second.port]) {
        let db = crate::usage::Ledger::open_database(path).unwrap();
        assert_eq!(
            db.query("SELECT port FROM ports", &[]).unwrap(),
            [i64::from(port)]
        );
    }
    fs::remove_dir_all(scope).unwrap();
}
