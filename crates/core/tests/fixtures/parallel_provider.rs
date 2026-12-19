// Both children must be running before the parent releases either of them.
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    time::{Duration, Instant},
};

fn main() {
    let home = PathBuf::from(env::var_os("HOME").unwrap());
    let exe = env::current_exe().unwrap();
    let name = exe.file_stem().unwrap().to_str().unwrap();
    let other = match name {
        "opencode" => "gemini",
        "gemini" => "opencode",
        _ => panic!("unknown fixture"),
    };
    let prompt = io::read_to_string(io::stdin()).unwrap();
    assert!(prompt.contains("Parallel fixture"));
    assert!(!env::args().any(|arg| arg.contains("Parallel fixture")));
    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(home.join(format!("{name}.calls")))
            .unwrap(),
        "started"
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !home.join(format!("{other}.calls")).exists() || !home.join("release").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    if name == "gemini" {
        println!(
            "{}",
            r#"{"response":"design complete","stats":{"models":{"demo":{"tokens":{"input":6,"candidates":2}}}}}"#
        );
    } else if !home.join("retry").exists() {
        println!(
            "{}",
            r#"{"type":"step_finish","part":{"id":"failed","cost":0.125,"tokens":{"input":1,"output":1}}}"#
        );
        std::process::exit(7);
    } else {
        println!(
            "{}",
            r#"{"type":"text","part":{"text":"engineering complete"}}"#
        );
        println!(
            "{}",
            r#"{"type":"step_finish","part":{"id":"only","cost":0.25,"tokens":{"input":3,"output":2}}}"#
        );
    }
}
