use kitweft_core::updates::installer::{Action, apply};
use std::{env, io, path::Path};
fn main() -> io::Result<()> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    let text = |i: usize| args[i].to_str().unwrap_or_default();
    let (prefix, action) = match args.as_slice() {
        [flag, prefix, _, archive, sha, _]
            if flag == "--prefix" && text(2) == "install" && sha == "--sha256" =>
        {
            (prefix, Action::Install(Path::new(archive), text(5)))
        }
        [flag, prefix, _, _] if flag == "--prefix" && text(2) == "rollback" => {
            (prefix, Action::Rollback(text(3)))
        }
        [flag, prefix, _] if flag == "--prefix" && text(2) == "verify" => (prefix, Action::Verify),
        [flag, prefix, _] if flag == "--prefix" && text(2) == "uninstall" => {
            (prefix, Action::Uninstall)
        }
        _ => {
            return Err(io::Error::other(
                "Usage: kitweft-install --prefix ABSOLUTE_FOLDER install ARCHIVE --sha256 HASH | verify | rollback saved-ID | uninstall",
            ));
        }
    };
    let verifying = matches!(action, Action::Verify);
    if let Some(path) = apply(Path::new(prefix), action)? {
        println!("Previous version saved at {}", path.display());
    }
    if verifying {
        println!("Installed files match the local receipt");
    } else {
        println!("Installation state updated");
    }
    Ok(())
}
