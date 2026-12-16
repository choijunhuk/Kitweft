//! Explicit local smoke test. Require an exact reviewed binary and use an empty workspace.
use kitweft_core::extensions::{self, Kind, Outcome};
use std::{env, io, path::PathBuf};

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let expected = PathBuf::from(
        args.next()
            .ok_or_else(|| io::Error::other("Provide the absolute Craft Anything CLI path"))?,
    );
    let mcp = match args.next() {
        None => false,
        Some(arg) if arg == "--mcp" => true,
        _ => return Err(io::Error::other("Only --mcp is supported")),
    };
    let root = env::current_dir()?;
    if !expected.is_absolute() || args.next().is_some() || root.read_dir()?.next().is_some() {
        return Err(io::Error::other(
            "Use an empty folder and one absolute CLI path",
        ));
    }
    let settings =
        extensions::settings_file().ok_or_else(|| io::Error::other("HOME unavailable"))?;
    let tool = extensions::discover(&root, &settings)?
        .into_iter()
        .find(|t| t.kind == Kind::CraftAnything)
        .ok_or_else(|| io::Error::other("Craft Anything unavailable"))?;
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
    Ok(())
}
