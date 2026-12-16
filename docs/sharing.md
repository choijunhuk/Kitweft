# Local team exchange

Kitweft can compare and explicitly copy one reviewed text file between a project and an existing separate shared folder. Both copies are shown before replacement. If either copy changes after preview, the operation is refused. No background synchronization or network connection is made.

The Shared panel also supports an explicit Git branch exchange with an **existing local bare repository**. Enter its absolute folder and a branch name, then review the current local commit, the existing shared branch commit, the unpublished commit count, and every changed path. Publishing uses the exact reviewed commit and a Git lease. It refuses a non-fast-forward branch, a changed review, active Git hooks, URL rewriting, private configuration/key paths, and more than 100 commits or 1,000 changed paths. The command permits only local file transport and skips client push hooks. Nothing is pushed to a URL or to the project's configured remotes.

A commit can contain secrets in ordinary source paths. Review the complete commit content with your usual Git tools before publishing. A project may also have uncommitted changes, which are not included in the reviewed commit. Local bare-repository hooks and Git configuration are inspected before publishing, though another process can change them between the inspection and the Git operation. This is an explicit file-based team handoff, not a remote development server or live collaborative editor.

## Live editing in a trusted shared folder

1. Open **Shared files**. Enter an absolute directory outside the project and a relative text file path. The local file and parent directories must exist. Select **Compare**. For a new shared document, first review and publish the initial copy.
2. **Join live viewer** follows the shared copy without writing. **Join live editor** starts from the shared text and publishes edits automatically. It does not upload an unrelated local draft on join. All participants must agree to use the same shared document.
3. Leave the panel or choose **Pause live sync** to stop future synchronization. An operation already in progress may finish. **Reconnect** checks the current shared version before continuing. Disconnected drafts are in memory only. Copy important drafts to a safe location before quitting.
4. Choose **Compare conflicts** to see the original and both alternatives for each overlap. Choose your change or the peer change for every conflict and preview the combined text. Independent changes stay in the result. You can also preview either whole copy. Confirm the complete result separately. If the peer edits again before confirmation, Kitweft keeps your draft and requests another review. Large or ambiguous comparisons may require whole-copy review.
5. **Save synced version to project** explicitly updates the local file for an editor. Kitweft refuses this if the local copy changed since joining or saving. Leaving the session never reverts a published change. A shared refresh can clear local undo history to prevent an old undo from erasing someone else's work.

The active panel checks the file about every 750 ms. It merges independent edits using the last synchronized version as the common base. Conflicts and oversized comparisons pause publication without inserting conflict markers. The limit is 1 MiB of UTF-8. Detected sensitive content is refused, but the checks cannot identify every secret. Never enter sensitive text in a live editor.

Use a filesystem with coherent locking and atomic replacement. Cooperating Kitweft editors use a sibling lock file. Cloud sync folders with separate local replicas, filesystems without working locks, and simultaneous writes by other editors can lose changes. Set access rights on the folder for each OS user. The viewer choice is local to Kitweft and does not revoke filesystem permissions. Administrators can block **Shared workspace publishing** or **Outbound data handoff** in local workspace permissions.

Two concurrent Rust clients and a viewer were tested with temporary folders on one Mac. The desktop test observed a peer edit, paused on navigation, preserved a draft, resumed and saved a reviewed copy. Separate machines, network filesystems, remote account authentication and multi-user OS permissions were not tested.

## Remote development terminal

In **Shared files**, enter an explicit `user@host`, a port (blank selects 22), and an absolute folder on a trusted POSIX machine. Review all three before connecting. Kitweft runs the system [OpenSSH client](https://man.openbsd.org/ssh.1) directly, with a terminal attached. Local shell substitution is not used. On the server it enters the selected folder and starts an interactive POSIX shell. This does not upload the project or open remote files in local editor tabs.

The connection requires an already trusted host key and noninteractive authentication, such as an existing key or agent. Kitweft ignores SSH configuration files, so use a real host name instead of a config alias. Password authentication prompts, forwarding, control sockets, SSH escape commands and automatic reconnection are disabled. See [OpenSSH client settings](https://man.openbsd.org/ssh_config.5). The app does not install keys or change known hosts.

The terminal displays its target. Selecting the same live connection reuses that tab. Commands are sent only to that session. Remote tabs cannot supply or receive local broadcasts, and remote failure output is not offered to the AI log action. Never type passwords or tokens into the command field. Disconnect ends the local SSH client. Independently running jobs on the server can continue.

The **Remote SSH terminals**, **Terminals and service commands** and **Outbound data handoff** permissions apply at review, launch and new input. A revoked permission does not erase output or undo commands already sent.

Tests used a disposable PTY client and a local TCP listener that closed before authentication. The installed OpenSSH client also passed a configuration-only check. Authenticated remote operation needs a separately authorized host.
