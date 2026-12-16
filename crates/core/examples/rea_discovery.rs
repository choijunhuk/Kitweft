//! Explicit smoke check for a local, separately reviewed REA installation.
use kitweft_core::extensions::{self, Kind, Outcome};
use std::{env, io, path::PathBuf};
fn main() -> io::Result<()> {
    let root = env::current_dir()?;
    let mut args = env::args_os().skip(1);
    let node = PathBuf::from(
        args.next()
            .ok_or_else(|| io::Error::other("Expected Node path"))?,
    );
    let entry = PathBuf::from(
        args.next()
            .ok_or_else(|| io::Error::other("Expected REA entry path"))?,
    );
    if !node.is_absolute()
        || !entry.is_absolute()
        || args.next().is_some()
        || root.read_dir()?.next().is_some()
    {
        return Err(io::Error::other(
            "Provide absolute Node and REA paths in an empty folder",
        ));
    }
    let settings =
        extensions::settings_file().ok_or_else(|| io::Error::other("No settings folder"))?;
    let tool = extensions::discover(&root, &settings)?
        .into_iter()
        .find(|t| t.kind == Kind::Rea)
        .ok_or_else(|| io::Error::other("REA not discovered"))?;
    let plan = extensions::prepare_mcp(&root, &tool)?;
    if plan.executable != node.canonicalize()?
        || plan.arguments != [entry.canonicalize()?.to_string_lossy().as_ref(), "mcp"]
    {
        return Err(io::Error::other("Unexpected MCP launch plan"));
    }
    match extensions::execute(plan, &settings, "")? {
        Outcome::Report(message) => println!("{message}"),
        Outcome::Launched(_) => return Err(io::Error::other("Expected a discovery report")),
    }
    Ok(())
}
