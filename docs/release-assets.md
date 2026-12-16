# Release assets

Open the release assets panel and refresh the current repository. The list includes assets from recent releases only when a SHA-256 value is available. Select an asset, enter an existing absolute destination folder, inspect the repository, tag, name, size and checksum, then confirm the download. Kitweft checks the exact asset and destination again before writing. A downloaded file is data. It is never installed or executed from this panel.

The connected GitHub CLI account determines access. A missing checksum, changed asset, missing permission, network error or checksum mismatch stops the download. The panel does not replace an existing destination file.

The panel checks the ten most recent releases. It skips draft releases, missing digests, and tags or filenames outside its portable filename rules. The [GitHub CLI download command](https://cli.github.com/manual/gh_release_download) receives one exact filename pattern. The digest comes from [GitHub release asset metadata](https://docs.github.com/en/rest/releases/assets). A matching checksum does not establish the publisher's identity.

On a volume without hard links, Kitweft copies verified bytes into an exclusively created file. A failed copy may leave a partial file. Inspect the reported path before retrying.
