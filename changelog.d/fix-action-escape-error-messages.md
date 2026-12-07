### Fixed

- **The GitHub Action now escapes error messages in `::error::` workflow commands.** Before this fix, the Action printed structured error messages as raw text. A message can include text from the checkout, such as an unknown key in the Fallow config. A newline in that text started a new workflow command line. The Action now escapes `%`, CR, and LF in structured errors and in failed native renders. The Action also escapes the `fallow` stderr lines that it replays as `::debug::` lines. When a run prints no JSON, the Action stops workflow command processing with a random token while it replays raw `fallow` output.

(Related to [#4259](https://github.com/fallow-rs/fallow/issues/4259))
