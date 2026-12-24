### Fixed

- **A no-break space in a command template no longer stops the analysis.** Fallow panicked on a
  template of `zx`, `execa` or Bun, such as `` $`echo a${x}` ``, when the last space before the
  placeholder had more than one byte. Such a space comes from Option and Space on macOS, or from
  French, Chinese or Japanese text.
