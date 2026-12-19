# Preview packaging and download policy

Run `cargo xtask check` for formatting, strict Clippy, headless tests and a native build. Rust tests use synthetic ELF and PE files to check CPU rejection, archive contents and checksums. Graphical tests run separately.

## Creating a preview archive

Run `cargo xtask package` on the target OS. Supply an optional output directory to override `target/packages`. The task builds the desktop, supervisor and standalone installer in the optimized release profile, extracts the archive for verification and writes SHA-256 files for the archive and installer. It never launches the app or publishes files.

- macOS requires `rustup target add aarch64-apple-darwin x86_64-apple-darwin`. The universal ZIP contains an ad hoc signed app without developer identity or notarization. macOS may block it. For development, `cargo xtask macos-dev` builds a local app in `target/debug`. Add `--universal` for both CPUs.
- Linux produces a tar.gz without system libraries. Verify dependencies and Wayland or X11 on each target distribution.
- Windows produces a ZIP. Test installation and terminal behavior on each target CPU.

## CI behavior

[Kitweft checks](../.github/workflows/kitweft-check.yml) runs formatting, strict Clippy, headless tests and a native build and preview packaging on macOS, Linux and Windows for pull requests and pushes to the repository's main branch. A manual `workflow_dispatch` additionally uploads short-lived workflow artifacts. It has read-only repository permissions and no release, tag, deployment, signing-secret or site-publication step.

For public archives, remap local Rust source paths and inspect the final binaries before upload. For example, in a Unix checkout with no spaces in the paths, use `RUSTFLAGS="--remap-path-prefix=$HOME=/build --remap-path-prefix=$PWD=/src/kitweft" CARGO_PROFILE_RELEASE_STRIP=symbols cargo xtask package`. A successful checksum check does not establish developer identity.

With a display available, run `cargo test --locked -p kitweft-desktop --features window-test --test window -- --workspace-checks` to reproduce the native UI checks. Linux CI uses `xvfb-run -a`. Each child has a separate temporary home. These checks cover Home draft review, project window isolation, editing and saving without Git, model selection without generation, and MCP registration, digest review and cancellation without launching a server.

Workflow artifacts are internal previews. A green CI result proves build and automated checks on that runner. Each runner tests installation and rollback. Windows and Linux runners also launch the installed binary in a temporary workspace. Windows checks the process window and responsiveness. Linux checks window visibility on an isolated Xvfb display. Physical device support, keyboard input, accessibility and signing remain separate checks.

## Public download gate

The [limited desktop preview](https://github.com/choijunhuk/Kitweft/releases/tag/v0.1.0-dev.6) has manual downloads for Apple Silicon Macs, Windows x64 and Linux x86_64. It is not eligible for automated updates. `docs/site/releases.json` stays empty until a verified channel build is available. A future entry needs `schema: 1` at the document root and fields `status: "published"`, `verified: true`, `installed: true`, `launched: true`, `channel`, `platform`, `architecture`, `version`, `url` and a 64-character `sha256`. The page accepts HTTPS GitHub release asset links whose tag matches the version. Choose stable, beta or nightly. The default view shows stable first, newest version first within each channel. Browser CPU hints are used locally when available. Manual choices take precedence. It never recommends a Windows or Linux binary when CPU detection is uncertain. Users can select their processor manually. A Mac universal binary can be recommended without knowing the CPU.

Before adding an entry, publish the exact file, fetch it again from its public URL, compare its hash with `<archive>.sha256`, verify its signature where applicable, and install and run it on the claimed OS and CPU. Record these results with the source commit. Then update the manifest with that verified URL and checksum. A workflow artifact alone does not meet the gate.

The static site contains English, Korean, Japanese and Simplified Chinese text. English is the fallback for unsupported locales. Windows and Linux archives are unsigned and have only been exercised on hosted runners. Keep system protections enabled.

The **Verify archive** action in Updates accepts a local archive with the preview filename for this OS and a sibling checksum whose filename ends in `.sha256`. It checks the digest, safe entry names and the expected application and supervisor paths without extracting or executing the selected archive. This does not establish publisher identity, inspect the binary architecture inside the file or install an update. The channel selector is a preference. Preview packages do not carry a release-channel claim.

## Identifying a build

Run the desktop executable with `--version` to identify the build. Use `--third-party-notices` to read the bundled Lobe Icons and adapted GPUI input notices without opening a window. The release asset `Kitweft-licenses.json` lists the dependency and asset inventory.

## Local installation and recovery

### Desktop controls in the source build

The published dev.6 app predates these controls. In a newer source build, start a portable copy outside `KitweftPreview`, close the installed copy and stop supervised services. Keep the archive and its original `.sha256` sidecar together. Open **All tools → Updates → Choose app archive**. Check the source, destination, and SHA-256 against a trusted release before selecting **Confirm installation**. If supported settings are present, review the listed files and choose **Back up and apply** or **Apply without backup**. The checkpoint covers supported project metadata, groups and the last workspace, not extensions, usage, transcripts, indexes or credentials. A changed settings file invalidates the review. The backup option stops before installation if the checkpoint fails. A successful checkpoint ID remains available even if installation fails.

Cancel leaves the installation unchanged. The app neither launches the installed copy nor migrates your data.

The active copy is in `KitweftPreview/current` under your home folder. Replacing a verified copy retains its folder as `saved-…`. Choose **Saved versions** to list copies by UTC save time and original archive hash. The list reads receipt metadata only. Select **Review version** to verify the files, then inspect the receipt digest and confirm rollback. If the receipt changed after listing, refresh the list first. A changed installation or modified rollback receipt invalidates review. Keep a separate backup of user data. Restoring application files does not restore settings.

### Command-line controls

The portable archive works without an installer. For verification and rollback, download the optional command-line helper for your platform and its matching archive. Keep both in the same folder. The helper does not download the app. Verify both files against independently trusted hashes before running anything. The Windows and Linux helpers are unsigned.

- [macOS](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/kitweft-install) · [SHA-256](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/kitweft-install.sha256)
- [Windows x64](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/kitweft-install-windows-x64.exe) · [SHA-256](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/kitweft-install-windows-x64.exe.sha256)
- [Linux x86_64](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/kitweft-install-linux-x86_64) · [SHA-256](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/kitweft-install-linux-x86_64.sha256)

From that folder, use an absolute destination that you own. Replace `EXPECTED_DIGEST` with the verified **archive** SHA-256, not the installer's hash.

**Windows PowerShell**

```powershell
.\kitweft-install-windows-x64.exe --prefix "$env:LOCALAPPDATA\KitweftPreview" install "$PWD\Kitweft-windows-x64-preview.zip" --sha256 EXPECTED_DIGEST
.\kitweft-install-windows-x64.exe --prefix "$env:LOCALAPPDATA\KitweftPreview" verify
```

**Linux**

```sh
chmod u+x ./kitweft-install-linux-x86_64
./kitweft-install-linux-x86_64 --prefix "$HOME/KitweftPreview" install "$PWD/Kitweft-linux-x86_64-preview.tar.gz" --sha256 EXPECTED_DIGEST
./kitweft-install-linux-x86_64 --prefix "$HOME/KitweftPreview" verify
```

**macOS**

```sh
chmod u+x ./kitweft-install
./kitweft-install --prefix "$HOME/KitweftPreview" install "$PWD/Kitweft-macos-universal-preview.zip" --sha256 EXPECTED_DIGEST
./kitweft-install --prefix "$HOME/KitweftPreview" verify
```

For a local build, use the standalone Rust installer. Build it with `cargo build --locked --release -p kitweft-core --bin kitweft-install` or use a matching prebuilt executable. No Python or Rust installation is needed to run the binary. It calls system archive and checksum utilities and checks signatures on macOS. Use a separately trusted SHA-256 value. A digest beside an untrusted download cannot prove who published it. It does not configure login items, start the application, or change OS security settings.

```sh
target/release/kitweft-install --prefix "$HOME/KitweftPreview" install ARCHIVE --sha256 EXPECTED_DIGEST
target/release/kitweft-install --prefix "$HOME/KitweftPreview" verify
target/release/kitweft-install --prefix "$HOME/KitweftPreview" rollback saved-ID
target/release/kitweft-install --prefix "$HOME/KitweftPreview" uninstall
```

The `verify` command compares installed files with the local receipt without switching versions. It cannot establish publisher identity.

On Windows, use `target\release\kitweft-install.exe` and an absolute private destination. Close the application and supervised services before changing versions. The active directory is `current`. Upgrades and reversible removal preserve a `saved-…` directory. Use its printed name to restore. The operation does not migrate or delete user settings. If interrupted between renames, inspect the prefix for the saved folder. Verify no installer is running before removing an orphaned empty `.install-lock` directory.

Run `cargo test --locked -p kitweft-core --lib updates::installer` to check synthetic ELF and PE headers, invalid archive members and interrupted activation. These fixtures do not establish native OS compatibility.

### Check a local preview with Rust

Native CI runs this check on the newly built archive before artifact upload. It does not verify desktop launch or device compatibility.

Run `cargo xtask verify-package PATH_TO_ARCHIVE` alongside the matching `.sha256` file. The Rust task checks the archive, installs into a private temporary directory, verifies the receipt and macOS bundle where applicable, uninstalls, restores the saved version and verifies again. It uses the same Rust installer library as the standalone CLI. It never runs an executable supplied by the archive. No Python or shell script is needed. OS archive tools and macOS signing utilities are still required. A matching adjacent checksum detects corruption but cannot authenticate the publisher.

### Check a GitHub release

In Updates, enter a trusted GitHub owner/repository and select a channel.
The signed-in GitHub CLI reads [the catalog](https://docs.github.com/en/rest/repos/contents)
at `docs/site/releases.json` and [release metadata](https://docs.github.com/en/rest/releases).
Entries must specify a channel. The default catalog is empty until publication.
Review the account, tag, asset, digest and destination before confirming.
Kitweft rechecks the selection, [downloads the asset](https://cli.github.com/manual/gh_release_download)
into a new versioned directory and verifies its size, SHA-256 and archive layout.
Installation is a separate action. Both digest sources belong to the selected repository.
They cannot establish publisher identity or replace code signing.

### Prepare package manager drafts

After publishing and testing stable archives, place the exact release ZIPs in
one folder, using the filenames in the reviewed release catalog. Replace
`OWNER/REPO` with the GitHub source and choose new output directories.

```sh
cargo xtask manifest homebrew OWNER/REPO docs/site/releases.json target/releases target/cask-draft
cargo xtask manifest winget OWNER/REPO docs/site/releases.json target/releases target/winget-draft
```

The Rust command checks the repository, release channel, verification flags,
archive SHA-256 and required executable paths. It rejects preview filenames
and mismatched stable tags across Windows architectures. An empty catalog
cannot produce a draft. The command does not publish, sign or install anything.
Catalog flags are supplied by the release maintainer. Verify binary architecture,
signatures and launch behavior separately on each supported device.

Review the [Homebrew Cask](https://docs.brew.sh/Cask-Cookbook) in a test tap.
The universal ZIP must contain `Kitweft.app`. The three WinGet manifests use
the [installer](https://github.com/microsoft/winget-cli/blob/master/schemas/JSON/manifests/latest/manifest.installer.latest.json),
[version](https://github.com/microsoft/winget-cli/blob/master/schemas/JSON/manifests/latest/manifest.version.latest.json)
and [default locale](https://github.com/microsoft/winget-cli/blob/master/schemas/JSON/manifests/latest/manifest.defaultLocale.latest.json)
schemas. Validate the directory with `winget validate --manifest target/winget-draft`
on Windows. Confirm that the portable install keeps `kitweft-supervise.exe`
beside `Kitweft.exe` and that a supervised service works before submission.
