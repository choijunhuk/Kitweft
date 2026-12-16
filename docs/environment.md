# Environment snapshots

Select Refresh and Compare to compare the saved project environment with the current device. The report marks platform differences for review, missing tools or lockfiles as unavailable, and missing version evidence as unknown. A matching report still requires manual validation of native dependencies and behavior.

The comparison reads a local snapshot and current inventory. It does not install tools or reconstruct a device. Snapshot contents contain versions, dependency metadata and lockfile fingerprints. Native binary compatibility, package availability and credentials cannot be proved by these values.

## Local dependency review

Refresh also checks direct dependency declarations, version pins, known lockfiles, and a bounded source scan. It reports conflicting Node declarations or pins, exact npm requirements that differ from a locally locked version, missing or different tool versions, packages with no direct text reference, and missing local license metadata. A possible-unused result is only a candidate for human review. Import names can differ from package names, build tools may run without imports, and ignored, unreadable, or oversized source trees cannot establish unused status. Unreadable pins and older npm lock formats are marked unknown. License metadata is not a legal determination. The scan reads at most 2,000 entries and 4 MiB of source text, skips generated folders and links, and does not contact a registry. It shows when findings exceed the 200-item display limit.

Selecting a dependency command creates a review tied to the current manifests and lockfiles. The panel shows effects such as downloads, hooks, project code execution, or registry access. Choosing **Use in Services** rechecks those files and only prepares the command. A changed file requires a new review. Package manager installation, upgrades, audits, and compatibility validation still require an explicit run in Services and may need network access.

## Offline npm, Rust and Python advisory review

Open Environment and choose **Choose OSV file** or enter an absolute path. Select **Check local advisories** to compare the saved [npm lockfile](https://docs.npmjs.com/cli/v11/configuring-npm/package-lock-json/) with a single [OSV record](https://ossf.github.io/osv-schema/) or a JSON array of records from a trusted source. Kitweft reads the files locally without fetching a feed or running a package manager.

The checker also reads Cargo-generated version 3/4 Cargo.lock files and exact requirements.txt pins. Only crates.io registry packages are compared. Local and alternate sources are skipped. Python names ignore case and normalize runs of dots, hyphens and underscores. Conditional and non-exact requirements are skipped. An ECOSYSTEM range without an explicit matching version requires review. If the input has no active records for an entire detected ecosystem, the panel lists that coverage gap.

The checker compares direct and nested npm packages by name and locked version, deduplicating identical versions. Explicit affected versions and simple three-part SEMVER ranges with introduced, fixed and last_affected boundaries are supported. Unsupported ranges and prereleases without exact matches require manual review. Withdrawn records are excluded. Linked packages or entries without comparable version data can be skipped. Review the skipped count and recheck after updating either file.

Limits are lockfile versions 2 and 3, 20 MiB of lock data, 8 MiB of advisory JSON, 10,000 advisories, 100,000 comparisons and 200 displayed findings. A zero-match result applies only to the supplied records. It is not a security clearance or a substitute for current upstream advisories.

## Project versions and shared tool installations

**Preview Rust**, **Preview Node** and **Preview Python** show the affected path and proposed contents before writing. A simple existing `rust-toolchain.toml`, `.nvmrc` or `.python-version` can be switched after reviewing the old and new values. Kitweft preserves CRLF and final newline choices. It rejects links, competing pins and additional settings it cannot safely preserve. Support for mise conflict detection covers common project-local tool declarations, not every TOML expression or inherited configuration. Check the active runtime after switching. A project pin does not itself run an installer, though a runtime manager can download the requested version when next invoked.

**Shared tool installations** prepares a separate service command. Choose a manager, enter a target and review the exact command and its impact. **Prepare manager command** places it in Services. Start is a separate action. The launcher rechecks the shell permission, selected executable, SHA-256 and command, and uses the executable's volume root as working directory. Global changes can affect other projects. Inspect the terminal result and refresh the tool inventory. Keep trusted managers on PATH and avoid concurrent changes to executables or pin files during confirmation.

- [rustup](https://rust-lang.github.io/rustup/basics.html) accepts a numeric version or a release channel. Updates require an explicit channel and skip rustup self-update.
- [pyenv](https://github.com/pyenv/pyenv/blob/master/COMMANDS.md) and [nvm](https://github.com/nvm-sh/nvm) accept an exact three-part version. On Unix the nvm command sources the external nvm.sh in a separate shell. A missing manager is reported before launch.
- [mise](https://mise.jdx.dev/cli/install.html) accepts `node@22.14.0`, `python@3.13.2` or `rust@1.85.0` and other three-part versions. Install the desired version before changing the project's pin. The app does not automatically remove the prior runtime.
- [Homebrew](https://docs.brew.sh/Manpage) targets a named Node, Python or Rust formula. Versioned formulas must exist. Review shared dependencies and cleanup behavior before proceeding.

The GUI fixture checks command binding with **rustup toolchain list** and installs a generated local Node dependency using offline npm ci. It never confirms an actual shared installation or removal.
