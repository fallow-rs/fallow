### Fixed

- **A slow exit of a signed extension no longer discards its complete result.** Runtime coverage and `fallow viz` failed when the extension needed more than 250 ms to exit after its response, for example on a busy machine. Fallow now stops the extension and keeps the response. When an extension stops before its response is complete, or fails after it, the error message shows the exit status or the forced stop. (Closes [#8015](https://github.com/fallow-rs/fallow/issues/8015))
