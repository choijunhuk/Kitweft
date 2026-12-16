//! Detached OpenSSH signatures cover the manifest bytes, not the executable.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Proof {
    signers: Vec<u8>,
    signature: Vec<u8>,
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() || m.len() > MAX_CONFIG => {
            return Err(io::Error::other("Invalid signature or trust file"));
        }
        _ => (),
    }
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(MAX_CONFIG + 1)
        .read_to_end(&mut data)?;
    if data.is_empty() || data.len() as u64 > MAX_CONFIG {
        return Err(io::Error::other("Invalid signature or trust file"));
    }
    Ok(Some(data))
}

fn verifier() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let path = PathBuf::from(
        std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("SystemRoot unavailable"))?,
    )
    .join("System32/OpenSSH/ssh-keygen.exe");
    #[cfg(not(windows))]
    let path = PathBuf::from("/usr/bin/ssh-keygen");
    if !path.is_absolute() || !path.is_file() {
        return Err(io::Error::other(
            "System OpenSSH signature verifier unavailable",
        ));
    }
    Ok(path)
}

pub(super) fn verify(
    source: &Path,
    settings: &Path,
    publisher: &str,
    bytes: &[u8],
    unsigned: bool,
) -> io::Result<Option<Proof>> {
    let trust = settings.with_file_name("extension-signers");
    let signers = read(&trust)?;
    let mut sig_path = source.as_os_str().to_owned();
    sig_path.push(".sig");
    let sig_path = PathBuf::from(sig_path);
    let signature = read(&sig_path)?;
    if unsigned && signers.is_none() && signature.is_none() {
        return Ok(None);
    }
    if unsigned {
        return Err(io::Error::other(
            "Signed imports require unsigned=false. Unsigned imports are disabled with a trust file.",
        ));
    }
    let proof = Proof {
        signers: signers.ok_or_else(|| {
            io::Error::other("Configure trusted publishers in extension-signers first")
        })?,
        signature: signature.ok_or_else(|| io::Error::other("Missing detached .sig file"))?,
    };
    let mut command = Command::new(verifier()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .args([
            "-Y",
            "verify",
            "-n",
            "kitweft-extension-v1",
            "-I",
            publisher,
            "-f",
        ])
        .arg(&trust)
        .arg("-s")
        .arg(&sig_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().expect("piped input");
    let data = bytes.to_vec();
    let writer = std::thread::spawn(move || input.write_all(&data));
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(15)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(other
                    .err()
                    .unwrap_or_else(|| io::ErrorKind::TimedOut.into()));
            }
        }
    };
    let written = writer
        .join()
        .map_err(|_| io::Error::other("Signature input interrupted"))?;
    if !result?.success()
        || written.is_err()
        || read(&trust)?.as_ref() != Some(&proof.signers)
        || read(&sig_path)?.as_ref() != Some(&proof.signature)
    {
        return Err(io::Error::other(
            "Manifest signature invalid, changed or untrusted",
        ));
    }
    Ok(Some(proof))
}
