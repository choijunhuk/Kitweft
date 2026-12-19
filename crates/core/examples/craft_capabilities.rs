//! Explicit local smoke test. Require an exact reviewed binary and use an empty workspace.
use kitweft_core::extensions::{self, Kind, Outcome};
use std::{env, io, path::PathBuf};

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let expected = PathBuf::from(
        args.next()
            .ok_or_else(|| io::Error::other("Provide the absolute Craft Anything CLI path"))?,
    );
    let mode = args.next();
    let manual = mode.as_deref() == Some(std::ffi::OsStr::new("--manual-mcp"));
    let mcp = manual || mode.as_deref() == Some(std::ffi::OsStr::new("--mcp"));
    if mode.is_some() && !mcp {
        return Err(io::Error::other("Expected --mcp or --manual-mcp"));
    }
    let root = env::current_dir()?;
    if !expected.is_absolute() || args.next().is_some() || root.read_dir()?.next().is_some() {
        return Err(io::Error::other(
            "Use an empty folder and one absolute CLI path",
        ));
    }
    let settings =
        extensions::settings_file().ok_or_else(|| io::Error::other("HOME unavailable"))?;
    if manual {
        // Keep both the temporary registry and the activity receipt inside the test folder.
        if settings != root.join(".kitweft/extensions.json") {
            return Err(io::Error::other("Set HOME to the empty test directory"));
        }
        let review = extensions::audit::review_manual(
            &root,
            &settings,
            "Local Craft fixture",
            &expected,
            &["--clean-room".into(), "mcp".into()],
        )?;
        extensions::audit::register_reviewed(&root, &settings, review)?;
    }
    let tool = extensions::discover(&root, &settings)?
        .into_iter()
        .find(|t| {
            if manual {
                t.name == "Local Craft fixture" && matches!(t.kind, Kind::ManualMcp(_, Some(_)))
            } else {
                t.kind == Kind::CraftAnything
            }
        })
        .ok_or_else(|| io::Error::other("Craft Anything unavailable"))?;
    if manual && extensions::prepare(&root, &tool, "").is_ok() {
        return Err(io::Error::other("Unexpected general execution access"));
    }
    let plan = if mcp {
        extensions::prepare_mcp(&root, &tool)?
    } else {
        extensions::prepare_capabilities(&root, &tool)?
    };
    if plan.executable != expected.canonicalize()?
        || plan.arguments != ["--clean-room", if mcp { "mcp" } else { "capabilities" }]
    {
        return Err(io::Error::other("Unexpected executable or arguments"));
    }
    match extensions::execute(plan, &settings, "")? {
        Outcome::Report(summary) => println!("{summary}"),
        Outcome::Launched(_) => return Err(io::Error::other("Missing capability report")),
    }
    if manual {
        let rows = extensions::activity::recent(&root)?;
        if rows.len() != 1
            || !rows[0].contains("Manual MCP")
            || !rows[0].ends_with("MCP discovery · report received")
        {
            return Err(io::Error::other("Missing manual discovery receipt"));
        }
        extensions::unregister(&settings, &tool.name)?;
        println!("PASS manual registration, discovery-only access, receipt and removal");
    }
    Ok(())
}
