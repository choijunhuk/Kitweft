use kitweft_core::git::{changes, set_staged};
use std::{fs, process::Command};

#[test]
fn trusted_git_respects_configured_clean_filter() {
    const CHILD: &str = "KITWEFT_FILTER_FIXTURE";
    if let Some(dir) = std::env::var_os(CHILD) {
        let root = std::path::Path::new(&dir);
        let item = changes(root)
            .unwrap()
            .into_iter()
            .find(|c| c.path == std::path::Path::new("a.txt"))
            .unwrap();
        set_staged(root, &item, true).unwrap();
        let blob = Command::new("git")
            .current_dir(root)
            .args(["show", ":a.txt"])
            .output()
            .unwrap();
        assert!(blob.status.success());
        assert_eq!(blob.stdout, b"ABC");
        return;
    }
    // Give only the child test a temporary global config. Never mutate the user's configuration.
    let root = std::env::temp_dir().join(format!("kitweft-filter-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .arg(&root)
            .status()
            .unwrap()
            .success()
    );
    let config = root.join(".git/config-test");
    fs::write(
        &config,
        "[filter \"upper\"]\nclean = tr a-z A-Z\nrequired = true\n",
    )
    .unwrap();
    fs::write(root.join(".gitattributes"), "*.txt filter=upper\n").unwrap();
    fs::write(root.join("a.txt"), "abc").unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .env(CHILD, &root)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["--exact", "trusted_git_respects_configured_clean_filter"])
        .status()
        .unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(status.success());
}
