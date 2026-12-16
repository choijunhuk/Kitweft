//! Read package identity from Cargo-generated v3/v4 lockfiles without executing project code.
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

pub struct Package {
    pub name: String,
    pub version: String,
    pub source: Option<String>,
}
impl Package {
    pub fn crates_io(&self) -> bool {
        self.source.as_deref() == Some("registry+https://github.com/rust-lang/crates.io-index")
    }
}

pub fn read(file: &Path) -> io::Result<Vec<Package>> {
    let info = file.symlink_metadata()?;
    if !info.is_file() || info.len() > 20 * 1024 * 1024 {
        return Err(io::Error::other(
            "Expected a regular Cargo.lock under 20 MiB",
        ));
    }
    let mut text = String::new();
    fs::File::open(file)?
        .take(20 * 1024 * 1024 + 1)
        .read_to_string(&mut text)?;
    if text.len() > 20 * 1024 * 1024 {
        return Err(io::Error::other("Cargo.lock grew beyond size limit"));
    }
    parse(&text)
}
fn parse(text: &str) -> io::Result<Vec<Package>> {
    let invalid = || io::Error::other("Unsupported Cargo.lock package record");
    let mut records = Vec::new();
    let mut fields = std::collections::BTreeMap::new();
    let mut inside = false;
    let mut format = None;
    for line in text.lines().map(str::trim).chain(["[[end]]"]) {
        if line.starts_with('[') {
            if inside {
                let name: String = fields.remove("name").ok_or_else(invalid)?;
                let version: String = fields.remove("version").ok_or_else(invalid)?;
                if name.is_empty()
                    || version.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                    || !version
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-+.".contains(&b))
                {
                    return Err(invalid());
                }
                records.push(Package {
                    name,
                    version,
                    source: fields.remove("source"),
                });
            }
            inside = line == "[[package]]";
            if line.starts_with("[[") && !inside && line != "[[end]]" {
                return Err(invalid());
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !inside {
            if key == "version" && records.is_empty() {
                format = Some(value.trim());
            }
            continue;
        }
        if matches!(key, "name" | "version" | "source") {
            let parsed = serde_json::from_str::<String>(value.trim()).map_err(|_| invalid())?;
            if fields.insert(key, parsed).is_some() {
                return Err(invalid());
            }
        }
    }
    if !matches!(format, Some("3" | "4")) || records.is_empty() {
        return Err(invalid());
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_same_package_from_distinct_sources() {
        let text = "version = 4\n[[package]]\nname = \"foo\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n[[package]]\nname = \"foo\"\nversion = \"1.0.0\"";
        let rows = parse(text).unwrap();
        assert!(rows[0].crates_io() && !rows[1].crates_io());
        assert!(parse(&text.replace("foo", "../escape")).is_err());
        assert!(parse(&format!("{text}\nname = \"dup\"")).is_err());
        assert!(parse("version = 4").is_err());
    }
}
