### Performance

- **The first health run on a blobless partial clone no longer stalls in the git churn step.** In a clone that `git clone --filter=blob:none` made, `git log --numstat` fetched the missing file contents of each commit in a separate network request. Fallow now fetches all missing file contents of the churn window in one request before the walk. On a clone of a public library with 109 commits in the window, the churn step took 72 seconds before this change. A full clone runs no extra git process. (Closes [#5623](https://github.com/fallow-rs/fallow/issues/5623))
