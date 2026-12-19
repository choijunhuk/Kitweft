//! Fixed clean-room operation. Only staged PNG copies are passed to the CLI.
use super::*;

const MAX: u64 = 16 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Pair {
    pub(super) paths: [PathBuf; 2],
    hashes: [String; 2],
}

fn inspect(root: &Path, path: &Path) -> io::Result<String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| io::Error::other("Choose screenshots inside this workspace"))?;
    if !relative
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        || path.is_symlink()
        || path.canonicalize()? != path
    {
        return Err(io::Error::other(
            "Choose a regular workspace PNG without links",
        ));
    }
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX {
        return Err(io::Error::other("Expected a PNG up to 16 MiB"));
    }
    let mut header = [0; 24];
    fs::File::open(path)?.read_exact(&mut header)?;
    let width = u32::from_be_bytes(header[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(header[20..24].try_into().unwrap());
    if &header[..16] != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"
        || width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > 32_000_000
    {
        return Err(io::Error::other("Invalid or oversized PNG dimensions"));
    }
    crate::updates::digest(path)
}

impl Pair {
    pub(super) fn review(root: &Path, paths: [PathBuf; 2]) -> io::Result<Self> {
        crate::policy::check(root, crate::policy::Action::EditorRead)?;
        #[cfg(windows)]
        let paths = {
            let mut normalized = paths;
            for path in &mut normalized {
                let resolved = path.canonicalize()?;
                if *path != resolved && *path != crate::native_tool_path(&resolved) {
                    return Err(io::Error::other("Choose PNGs without redirected paths"));
                }
                *path = resolved;
            }
            normalized
        };
        if paths[0] == paths[1] {
            return Err(io::Error::other("Select two different PNG files"));
        }
        let hashes = [inspect(root, &paths[0])?, inspect(root, &paths[1])?];
        Ok(Self { paths, hashes })
    }
    pub(super) fn summary(&self) -> String {
        format!(
            "Compare two PNG copies · tolerance 0\n{:?} · SHA-256 {}\n{:?} · SHA-256 {}",
            self.paths[0], self.hashes[0], self.paths[1], self.hashes[1]
        )
    }
    pub(super) fn stage(&self, dir: &Path, command: &mut Command) -> io::Result<()> {
        let files = [dir.join("before.png"), dir.join("after.png")];
        for (i, dest) in files.iter().enumerate() {
            let mut out = fs::File::create_new(dest)?;
            let copied = io::copy(&mut fs::File::open(&self.paths[i])?.take(MAX + 1), &mut out)?;
            drop(out);
            if copied > MAX || crate::updates::digest(dest)? != self.hashes[i] {
                return Err(io::Error::other("Screenshot changed. Preview again."));
            }
        }
        let [before, after] = files.map(|p| crate::native_tool_path(&p));
        let utf8 = |path: PathBuf| {
            path.into_os_string()
                .into_string()
                .map_err(|_| io::Error::other("Temporary folder path is not UTF-8"))
        };
        command.arg(
            json!({"before":{"path":utf8(before)?},"after":{"path":utf8(after)?},"tolerance":0})
                .to_string(),
        );
        Ok(())
    }
    pub(super) fn report(&self, bytes: &[u8]) -> io::Result<String> {
        let invalid = || io::Error::other("Unexpected screenshot comparison result");
        let data: Value = serde_json::from_slice(bytes)?;
        let params = &data["params"];
        let result = &data["result"];
        if data["operation"] != "web_pixels_compare"
            || data["environment"]["clean_room"] != true
            || params["before_sha256"] != self.hashes[0]
            || params["after_sha256"] != self.hashes[1]
            || params["tolerance"] != 0
            || params["common_area"] != false
        {
            return Err(invalid());
        }
        if result["comparable"] == false {
            return Err(io::Error::other("Choose two PNGs with the same dimensions"));
        }
        let total = result["total_pixels"].as_u64().ok_or_else(invalid)?;
        let changed = result["differing_pixels"].as_u64().ok_or_else(invalid)?;
        if result["comparable"] != true || total == 0 || total > 32_000_000 || changed > total {
            return Err(invalid());
        }
        Ok(format!(
            "PNG · {changed} / {total} pixels differ ({:.2}%)",
            100. * changed as f64 / total as f64
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comparison_checks_paths_and_staged_bytes() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kw-pixel-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.join("project");
        fs::create_dir(&root).unwrap();
        let paths = [root.join("one.png"), root.join("two.png")];
        let header = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01";
        for file in &paths {
            fs::write(file, header).unwrap();
        }
        let pair = Pair::review(&root, paths.clone()).unwrap();
        let mut response = json!({"operation":"web_pixels_compare","environment":{"clean_room":true},"params":{"before_sha256":pair.hashes[0],"after_sha256":pair.hashes[1],"tolerance":0,"common_area":false},"result":{"comparable":true,"total_pixels":1,"differing_pixels":0}});
        assert!(
            pair.report(response.to_string().as_bytes())
                .unwrap()
                .contains("0.00%")
        );
        response["params"]["after_sha256"] = json!("changed");
        assert!(pair.report(response.to_string().as_bytes()).is_err());
        assert!(Pair::review(&root, [paths[0].clone(), paths[0].clone()]).is_err());
        let outside = dir.join("outside.png");
        fs::write(&outside, header).unwrap();
        assert!(Pair::review(&root, [paths[0].clone(), outside]).is_err());
        fs::write(&paths[1], b"changed").unwrap();
        assert!(pair.stage(&dir, &mut Command::new("unused")).is_err());
        assert!(Pair::review(&root, paths).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
#[ignore = "requires reviewed Craft Anything CLI 0.3.0, network-denied isolated home and two test screenshots"]
fn installed_craft_compares_staged_pngs() {
    let root = std::env::current_dir().unwrap();
    assert_eq!(std::env::var_os("HOME").unwrap(), root.as_os_str());
    let settings = settings_file().unwrap();
    let tool = discover(&root, &settings)
        .unwrap()
        .into_iter()
        .find(|t| t.kind == Kind::CraftAnything)
        .unwrap();
    let plan = prepare_pixels(
        &root,
        &tool,
        [root.join("before.png"), root.join("after.png")],
    )
    .unwrap();
    assert_eq!(
        plan.executable_sha256.as_deref(),
        Some("169d93455a28abafdf906a7e43184becea27dd8060dbd849e6c4ea92d5a1b7d2")
    );
    assert!(plan.is_pixel_comparison());
    let Outcome::Report(text) = execute(plan, &settings, "").unwrap() else {
        panic!("missing comparison")
    };
    assert_eq!(text, "PNG · 239487 / 4464640 pixels differ (5.36%)");
    println!("{text}");
    assert!(activity::recent(&root).unwrap()[0].ends_with("PNG comparison · report received"));
}
