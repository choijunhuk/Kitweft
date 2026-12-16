use kitweft_core::vault::{SystemStore, Vault};
use std::{
    env,
    io::{self, IsTerminal},
    path::Path,
};

fn run(args: &[String]) -> io::Result<()> {
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        println!(
            "Usage: kitweft-vault PROJECT list | register NAME | store NAME | remove NAME --yes"
        );
        println!(
            "Store reads secret bytes from piped stdin. Commands never accept a secret argument."
        );
        return Ok(());
    }
    if args.len() < 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected PROJECT and action",
        ));
    }
    let vault = Vault::<SystemStore>::system(Path::new(&args[0]))?;
    match (args[1].as_str(), args.get(2)) {
        ("list", None) => {
            for item in vault.references()? {
                println!(
                    "{}  {}",
                    item.name,
                    match item.stored {
                        Some(true) => "stored",
                        Some(false) => "missing",
                        None => "unavailable",
                    }
                );
            }
        }
        ("register", Some(name)) if args.len() == 3 => {
            vault.register(name)?;
            println!("Reference registered. Secret value remains missing until stored.");
        }
        ("store", Some(name)) if args.len() == 3 => {
            if io::stdin().is_terminal() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Pipe secret bytes through stdin; terminal input is refused",
                ));
            }
            vault.store_from_reader(name, &mut io::stdin().lock())?;
            println!("Secret stored in the operating system vault.");
        }
        ("remove", Some(name)) if args.len() == 4 && args[3] == "--yes" => {
            vault.remove(name)?;
            println!("Reference and stored secret removed.");
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Unrecognized vault action; use --help",
            ));
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    run(&env::args().skip(1).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    #[test]
    fn help_does_not_access_a_vault() {
        super::run(&["--help".into()]).unwrap();
        assert!(super::run(&["missing".into()]).is_err());
    }
}
