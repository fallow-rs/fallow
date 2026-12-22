### Fixed

- **Code Mode returns a result that contains half of an emoji.** A snippet can
  cut a string inside a character. Fallow now replaces the broken half with
  the Unicode replacement character.
- **Code Mode reports a result that is nested too deep.** Before, the call
  succeeded with an empty result. Now it fails with a clear message.
- **Code Mode checks the parameters of a host call once.** A `NaN` from a
  number object, a getter or `toJSON` no longer becomes `null`. Fallow
  refuses parameters with more than 100,000 values. A slow getter gives a
  timeout error.
- **Code Mode accepts a snippet that starts with a function.** A function
  declaration or a function call can now come before the `return` statement.
- **`--max-crap` rejects a negative, infinite or NaN value.** The command exits
  with code 2. The MCP server and the Node bindings also reject these values.
- **The MCP server and the Node bindings reject an invalid `tolerance`.**
  Before, they ignored the value when the regression gate was off. The CLI,
  MCP and Node also reject `NaN%` and `inf%`.
- **`fallow-lsp` gives the exit code of the LSP specification.** An `exit`
  without `shutdown` gives code 1. A rejected `shutdown`, a message that
  the server cannot read and a message that is cut off also give code 1.
- **`fallow-lsp` clears the diagnostics of a deleted file when it closes.** The
  editor does not have to report file changes.
- **The Node bindings name the option in an error.** An invalid `minScore`,
  `maxCrap` or `minOccurrences` gives `FALLOW_INVALID_INPUT`. A `NaN` or
  infinite number also gives an error with the option name.

### Security

- **MCP errors hide the text of a config or coverage file outside the project.**
  An error now shows only the path and the position. Before, it could show a
  field name or a value from the file.
