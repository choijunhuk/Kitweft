use kitweft_core::workflow::{self, Plan, Runner, State};
use std::{
    ffi::OsString,
    fs, io,
    io::{IsTerminal, Read},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
extern "C" fn interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}
#[cfg(windows)]
unsafe extern "system" fn interrupt(signal: u32) -> i32 {
    if signal == windows_sys::Win32::System::Console::CTRL_C_EVENT {
        INTERRUPTED.store(true, Ordering::SeqCst);
        1
    } else {
        0
    }
}
fn watch_interrupt() -> io::Result<()> {
    #[cfg(unix)]
    unsafe {
        if libc::signal(libc::SIGINT, interrupt as *const () as libc::sighandler_t) == libc::SIG_ERR
        {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(windows)]
    unsafe {
        if windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(interrupt), 1) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn exit_code(states: impl IntoIterator<Item = State>, interrupted: bool) -> i32 {
    if interrupted {
        130
    } else if states
        .into_iter()
        .any(|state| matches!(state, State::Failed | State::Cancelled))
    {
        1
    } else {
        0
    }
}

struct Options {
    root: PathBuf,
    file: Option<PathBuf>,
    run: bool,
    interactive: bool,
    list_effects: bool,
    reconcile: Option<String>,
    outcome: Option<bool>,
    reset_effect: Option<String>,
}
fn options(input: impl IntoIterator<Item = OsString>) -> Result<Options, String> {
    let mut args = input.into_iter();
    let mut root = None;
    let mut file = None;
    let mut run = false;
    let mut interactive = false;
    let mut list_effects = false;
    let mut reconcile = None;
    let mut outcome = None;
    let mut evidence_stdin = false;
    let mut reset_effect = None;
    let mut confirm_new_execution = false;
    while let Some(arg) = args.next() {
        if arg == "--root" {
            root = Some(PathBuf::from(args.next().ok_or("--root needs a path")?));
        } else if arg == "--file" {
            file = Some(PathBuf::from(args.next().ok_or("--file needs a path")?));
        } else if arg == "--run" {
            run = true;
        } else if arg == "--interactive" {
            interactive = true;
        } else if arg == "--list-effects" {
            list_effects = true;
        } else if arg == "--reconcile" {
            reconcile = Some(
                args.next()
                    .ok_or("--reconcile needs a task ID")?
                    .to_string_lossy()
                    .into_owned(),
            );
        } else if arg == "--outcome" {
            outcome = Some(
                match args
                    .next()
                    .ok_or("--outcome needs success or failure")?
                    .to_string_lossy()
                    .as_ref()
                {
                    "success" => true,
                    "failure" => false,
                    _ => return Err("--outcome must be success or failure".into()),
                },
            );
        } else if arg == "--evidence-stdin" {
            evidence_stdin = true;
        } else if arg == "--reset-effect" {
            reset_effect = Some(
                args.next()
                    .ok_or("--reset-effect needs a task ID")?
                    .to_string_lossy()
                    .into_owned(),
            );
        } else if arg == "--confirm-new-execution" {
            confirm_new_execution = true;
        } else {
            return Err(format!("Unknown option: {}", arg.to_string_lossy()));
        }
    }
    let special = usize::from(list_effects)
        + usize::from(reconcile.is_some())
        + usize::from(reset_effect.is_some());
    if special > 1 || (special > 0 && (file.is_some() || run || interactive)) {
        return Err("Choose one workflow or effect-record action".into());
    }
    if special == 0 && file.is_none() {
        return Err("--file is required for workflow validation or run".into());
    }
    if interactive && !run {
        return Err("--interactive requires --run".into());
    }
    if reconcile.is_some() != (outcome.is_some() && evidence_stdin)
        || (reconcile.is_none() && (outcome.is_some() || evidence_stdin))
    {
        return Err(
            "Reconciliation requires --reconcile ID --outcome success|failure --evidence-stdin"
                .into(),
        );
    }
    if reset_effect.is_some() != confirm_new_execution {
        return Err("Reset requires --reset-effect ID --confirm-new-execution".into());
    }
    Ok(Options {
        root: root.ok_or("--root is required")?,
        file,
        run,
        interactive,
        list_effects,
        reconcile,
        outcome,
        reset_effect,
    })
}
fn approved(line: &str, id: &str) -> bool {
    line.trim_end_matches(['\r', '\n']) == format!("resume {id}")
}

fn prompt(runner: &Runner, id: &str, reason: &str) -> Result<bool, String> {
    let step = runner
        .steps
        .iter()
        .find(|s| s.task.id == id && s.state == State::Paused)
        .ok_or("Paused step changed")?;
    // Bind input to this particular pause, even if the terminal has buffered pasted lines.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let response = format!("{id} {:06}", (stamp / 1000) % 1_000_000);
    eprintln!(
        "Paused at {id} ({reason})\n  {}\nType resume {response} to run this step. Any other input cancels.",
        step.task.command.escape_debug()
    );
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut line = String::new();
        let result = io::stdin().read_line(&mut line).map(|_| line);
        let _ = sender.send(result);
    });
    while !INTERRUPTED.load(Ordering::SeqCst) {
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok(line)) => return Ok(approved(&line, &response)),
            Ok(Err(error)) => return Err(error.to_string()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        }
    }
    Ok(false)
}

fn work() -> Result<i32, String> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "Usage: kitweft-flow --root FOLDER --file WORKFLOW.json [--run [--interactive]]\n       kitweft-flow --root FOLDER --list-effects\n       kitweft-flow --root FOLDER --reconcile ID --outcome success|failure --evidence-stdin\n       kitweft-flow --root FOLDER --reset-effect ID --confirm-new-execution\nDefault checks the workflow. Effects require independent reconciliation before another execution."
        );
        return Ok(0);
    }
    let options = options(args)?;
    let root = options
        .root
        .canonicalize()
        .map_err(|e| format!("Workspace: {e}"))?;
    if !root.is_dir() {
        return Err("--root must be an existing folder".into());
    }
    if options.list_effects {
        for (id, effect, state) in workflow::effect_records(&root)? {
            println!("{id} · {effect} · {state}");
        }
        return Ok(0);
    }
    if let Some(id) = &options.reconcile {
        let mut evidence = String::new();
        io::stdin()
            .take(2049)
            .read_to_string(&mut evidence)
            .map_err(|e| format!("Evidence: {e}"))?;
        if evidence.len() > 2048 {
            return Err("Evidence input exceeds 2048 bytes".into());
        }
        workflow::reconcile_pending(
            &root,
            id,
            options.outcome.unwrap(),
            evidence.trim_end_matches(['\r', '\n']),
        )?;
        println!("Recorded independently observed outcome for {id}. No workflow command started.");
        return Ok(0);
    }
    if let Some(id) = &options.reset_effect {
        workflow::reset_resolved_effect(&root, id)?;
        println!("Reset confirmed outcome for {id}. A future explicit Run may execute it again.");
        return Ok(0);
    }
    let file = options.file.as_ref().ok_or("--file is required")?;
    let metadata = fs::metadata(file).map_err(|e| format!("Workflow file: {e}"))?;
    if !metadata.is_file() || metadata.len() > 64 * 1024 {
        return Err("Workflow must be a regular JSON file up to 64 KiB".into());
    }
    let text = fs::read_to_string(file).map_err(|e| format!("Workflow: {e}"))?;
    let plan = Plan::parse(&text)?;
    println!("Valid workflow · {} tasks", plan.tasks.len());
    if !options.run {
        return Ok(0);
    }
    if options.interactive && !io::stdin().is_terminal() {
        return Err("Interactive workflow approvals require a terminal".into());
    }
    watch_interrupt().map_err(|e| format!("Could not monitor cancellation: {e}"))?;
    let mut runner = Runner::new(&root, plan).map_err(|e| format!("Cannot run workflow: {e}"))?;
    eprintln!("{}", runner.activity_label());
    let mut previous = runner
        .steps
        .iter()
        .map(|step| step.state)
        .collect::<Vec<_>>();
    if INTERRUPTED.load(Ordering::SeqCst) {
        runner.cancel();
    } else {
        runner.tick();
    }
    loop {
        if INTERRUPTED.load(Ordering::SeqCst) {
            runner.cancel();
            break;
        }
        for (state, step) in previous.iter_mut().zip(&runner.steps) {
            if *state != step.state {
                eprintln!("{} · {:?}", step.task.id, step.state);
                *state = step.state;
            }
        }
        if !runner.busy() {
            if !options.interactive {
                break;
            }
            let Some((id, reason)) = runner
                .paused()
                .first()
                .map(|(id, reason)| (id.to_string(), reason.to_string()))
            else {
                break;
            };
            let proceed = prompt(&runner, &id, &reason).unwrap_or_else(|error| {
                eprintln!("Could not read approval: {error}");
                false
            });
            if !proceed || INTERRUPTED.load(Ordering::SeqCst) {
                runner.cancel();
                break;
            }
            if let Err(error) = runner.resume(&id) {
                eprintln!("Could not resume: {error}");
                runner.cancel();
                break;
            }
            runner.tick();
            continue;
        }
        std::thread::sleep(Duration::from_millis(60));
        runner.tick();
    }
    println!("{}", runner.activity_label());
    for (index, step) in runner.steps.iter().enumerate() {
        println!("Step {} · attempt {}", index + 1, step.attempt);
        println!(
            "{} · {:?} · exit {}",
            step.task.id,
            step.state,
            step.exit_code
                .map_or_else(|| "unknown".into(), |n| n.to_string())
        );
        for line in step.log.lines() {
            println!("  {line}");
        }
    }
    if !runner.paused().is_empty() || !runner.needs_reconciliation().is_empty() {
        for (id, reason) in runner.paused() {
            eprintln!(
                "Paused at {id} ({reason}). This run has ended. Check previous effects before starting a new run. Use --run --interactive for in-process approval."
            );
        }
        for id in runner.needs_reconciliation() {
            eprintln!(
                "External outcome for {id} is unknown. Verify it independently in the provider or deployment system before starting dependent work."
            );
        }
        let failure = exit_code(runner.steps.iter().map(|step| step.state), false);
        return Ok(if failure == 0 { 3 } else { failure });
    }
    Ok(exit_code(
        runner.steps.iter().map(|step| step.state),
        INTERRUPTED.load(Ordering::SeqCst),
    ))
}
fn main() {
    match work() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approvals_are_bound_to_the_exact_paused_step() {
        assert!(approved(
            "resume deploy-check 123456\r\n",
            "deploy-check 123456"
        ));
        assert!(!approved(
            "resume deploy-check 123456",
            "deploy-check 654321"
        ));
        for value in ["resume previous", "yes", "", "resume deploy-check extra"] {
            assert!(!approved(value, "deploy-check"));
        }
        assert!(
            options([
                "--interactive".into(),
                "--root".into(),
                ".".into(),
                "--file".into(),
                "flow.json".into()
            ])
            .is_err()
        );
    }

    #[test]
    fn validates_required_flags_without_execution() {
        assert!(options(["--run".into()]).is_err());
        let parsed = options([
            "--root".into(),
            "/tmp".into(),
            "--file".into(),
            "flow.json".into(),
        ])
        .unwrap();
        assert!(!parsed.run);
        assert_eq!(parsed.file, Some(PathBuf::from("flow.json")));
        assert!(
            options([
                "--root".into(),
                "/tmp".into(),
                "--reconcile".into(),
                "send".into()
            ])
            .is_err()
        );
        assert!(
            options([
                "--root".into(),
                "/tmp".into(),
                "--reset-effect".into(),
                "send".into()
            ])
            .is_err()
        );
        assert!(
            options([
                "--root".into(),
                "/tmp".into(),
                "--reconcile".into(),
                "send".into(),
                "--outcome".into(),
                "success".into(),
                "--evidence-stdin".into()
            ])
            .is_ok()
        );
    }
    #[test]
    fn skipped_failure_handler_does_not_fail_successful_run() {
        assert_eq!(exit_code([State::Passed, State::Skipped], false), 0);
        assert_eq!(exit_code([State::Failed, State::Passed], false), 1);
        assert_eq!(exit_code([State::Cancelled], true), 130);
    }
}
