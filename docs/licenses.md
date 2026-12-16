# Offline license inventory

Run `cargo xtask licenses` from the project checkout. The Rust command invokes `cargo metadata --locked --offline`, follows only dependency packages reachable from workspace members, and lists their declared license expression or license file presence. If offline metadata needs an uncached crate, it falls back to all packages in `Cargo.lock`, including other target platforms. Missing local crate metadata remains marked for review. It checks tracked image and font assets for an adjacent `LICENSE` or `COPYING` file. It prints JSON to standard output and does not download packages or modify source files.

Items marked `review` need a human to inspect their upstream terms, attribution, and the exact distributed package. `unresolved` means the crate was in the lockfile but its local registry source was missing, so its declaration could not be checked. Tracked symlink assets are also marked for review. A declaration or nearby file is evidence to review, not a legal conclusion. The report does not establish whether an asset is embedded in a release, whether a license is compatible with Kitweft, or whether notices are complete.

The Rust command reports dependency names, versions and license declarations, plus asset paths. It omits license text, user secrets and private configuration. For release preparation, run it on the exact locked source revision, inspect every review item and verify the packaged files separately.

Headless fixture check is `cargo test --locked -p kitweft-core --bin kitweft-xtask licenses::`.
