# Local update preview and recovery

Kitweft can inspect a user-chosen local preview archive and its adjacent SHA-256 file. The selected stable, beta or nightly channel is a preference only. The current preview archives do not contain trusted channel metadata. For a remote release, [check a trusted GitHub repository](packaging.md#check-a-github-release) and confirm the download separately. The selected channel must match an explicit entry in the remote catalog. Downloading does not install or launch the application.

Before a future update, **Review local data format** reads the supported JSON settings in `.kitweft`. It rejects malformed data and formats newer than those supported by this build. **Create safety checkpoint** saves project groups, last workspace or editor paths, and project records including private notes. It lists the included files. The checkpoint excludes `extensions.json`, the usage database, search indexes, transcripts and OS secrets. Keep the existing installation and these excluded files until a separate update process has been verified.

For recovery, enter a local snapshot ID and preview one settings file. The preview shows a summary of the current and saved values. **Confirm restore this file** restores only that file. It rejects a restore if current bytes have changed since preview. When current data exists, the backup layer retains its exact previous bytes in a separate recovery file. A failed or stale preview does not overwrite the current file. Other settings files remain untouched.

The local backup is not a complete application rollback. No versioned binary replacement or migration occurs in this workflow. Device testing and user approval remain necessary before an installer or automatic updater is introduced.
