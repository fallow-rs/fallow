### Fixed

- **`--diff-file` and `--diff-stdin` read diffs without the `a/` and `b/`
  prefixes.** Fallow now reads the output of `git diff --no-prefix` and of
  `diff.mnemonicPrefix=true`. Before, such a diff matched no file, so a gate
  could pass on a change with findings.
- **Text that is not a unified diff exits with code 2.** This applies to
  `--diff-file` and `--diff-stdin`. Before, Fallow read such text as a change
  without files and could exit with code 0. An empty diff still means that no
  file changed.
- **A truncated or inconsistent diff exits with code 2.** Fallow refuses a file
  section without its `+++` line or its hunk, and a hunk with missing lines. It
  also refuses header lines that name different files. Before, a gate could pass
  because the changed lines were missing. Regenerate the diff with plain
  `git diff`.
- **The programmatic `diffFile` option refuses the same diffs.** The call now
  fails with the code `FALLOW_INVALID_DIFF_FILE`. An unreadable
  `$FALLOW_DIFF_FILE` still gives a report on the full project, and
  `request_outcomes` states the reason.
  (Closes [#7180](https://github.com/fallow-rs/fallow/issues/7180))
- **`fallow report --format sarif` keeps the rule levels of a `--production`
  run.** The dead-code JSON has a new optional `production` field. A saved
  report uses it to give `unused-dev-dependency` and
  `unused-optional-dependency` the level `none`, as the direct run does.
- **Two output files that differ only in letter case are refused on macOS and
  Windows.** For example, `--output-file R.json --json-file r.json` now exits
  with code 2 before the analysis. Before, the second report replaced the
  first one.
- **`-` is refused as an output file.** `--output-file -` created a file with
  the name `-`. It now exits with code 2, because the report goes to stdout
  when you omit the flag. To write to a file with that name, pass `./-`.

### Security

- **File names in clone suggestions are plain text in Markdown.** A file name
  with link, image or HTML syntax was live markup in `github-summary` and
  `markdown` output. Other free text in these reports has the same protection.
- **Project text no longer mentions GitHub users or links issues.** GitHub
  ignores a backslash before `@name` and `#12`. Fallow now puts a zero-width
  space after the `@` or `#`.
- **Bidirectional control characters are escaped in text output.** These
  characters can make a file name look like a different name. The
  `github-annotations` format also escapes terminal control characters.
- **Mermaid labels from `fallow viz` escape HTML.** A file name with HTML
  could add an element in a Mermaid host with loose security settings.
