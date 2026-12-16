# Ordered GitHub Clone and Fetch

The GitHub pane reviews an ordered batch before any network request. For Clone, enter one GitHub URL per line. Kitweft uses the selected account's local Clone parent and a repository-name folder, then displays every full destination. For Fetch, enter one absolute local Clone root per line in the existing local paths field. The preview shows each root, GitHub origin, and current commit.

Confirmation rechecks each item immediately before execution. Clone refuses an existing destination and rejects credential-bearing or non-GitHub URLs. Fetch refuses a changed origin, Git directory, commit, or repository root. The current account selection and Clone parent must still match the reviewed settings. Operations run in the shown order and stop on the first failure. Completed Clone folders, remote-tracking updates from completed Fetches, and a partial Clone destination remain for inspection. Kitweft does not remove or retry them automatically.

The test suite uses temporary local Git repositories and mock execution callbacks. It does not contact GitHub. Real authentication, network interruptions, and provider-specific credential prompts still require acceptance on supported devices.

## Repository path changes

Open a saved snapshot before refreshing, or refresh twice in one session. Kitweft compares the numeric account and repository IDs in both lists. A path change can represent a rename or an ownership transfer. Kitweft leaves the local Git origin untouched. Review any replacement separately.

Each request reads up to 100 repositories. Choose **Load more repositories** to extend the same snapshot. Previous and next page controls browse loaded entries without network calls. Comparison uses the snapshot preceding the refresh, including names beyond the first page. An account change, overlapping page or changed local origin stops the append. The list is bounded to 10,000 entries and the offline file to 4 MiB. Missing entries can reflect pagination or changed access. Older snapshots without IDs, duplicate IDs and mismatched accounts cannot establish a rename. Refresh failure leaves the previous snapshot labeled offline with its last confirmation time.

## Compare trusted local clones

Load a repository snapshot or open a saved one offline. Enter up to 20 absolute Git roots and choose **Compare selected local clones**. Kitweft reads Git status only on request. Choose trusted folders, since Git can invoke configured filters. No fetch is requested. Ahead and behind describe each local branch relative to its locally stored upstream. Refresh the refs separately to update those numbers. Untracked files count as changes. Conflicted paths are a subset of the changed files. The comparison stores counts in memory without carrying file names into the report.

The repository list marks matches only among the selected paths. Missing matches do not establish that a remote repository was deleted or that no other clone exists. **Local only** means Git reported no configured remote. Archived and fork badges come from the account snapshot. Older snapshots may lack those fields. Missing upstream counts and oversized status output remain unavailable.

## Compare two pull requests

In **Remotes & GitHub**, enter two open PR numbers such as `12 34` under **Open pull requests** and choose **Compare PR files**. Both must target the same branch on the selected GitHub origin. The snapshot identifies each base and head commit and lists up to 30 shared paths including old names from renames. Overlap can flag work worth coordinating. It cannot establish mergeability, and disjoint files can still have incompatible behavior.

This read-only check uses the current GitHub CLI account. It checks both revisions again after pagination and rejects incomplete results, including PRs above 3,000 files. GitHub requests share a 45-second budget. Run the comparison again after either branch changes.
