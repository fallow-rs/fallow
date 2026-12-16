### Fixed

- **`fallow fix` escapes glob metacharacters in the `ignoreExports` rules that it writes.** The rule for `app/[id]/page.tsx` was written as it is, so it did not match its own file and the duplicate export stayed in the report. The rule is now `app/[[]id[]]/page.tsx`, and the `add-to-config` action of the finding carries the same value.
  (Closes [#6703](https://github.com/fallow-rs/fallow/issues/6703))
- **`fallow fix` no longer adds an `ignoreExports` rule for a duplicate export that it removes.** When two files exported the same unused name, one run removed both `export` keywords and also added a `"exports": ["*"]` rule for both files. The rules then hid each later finding in those files. A location whose `export` the run removes now gets no rule.
  (Closes [#6704](https://github.com/fallow-rs/fallow/issues/6704))
- **`fallow fix` no longer writes package-relative rules into a config file above `--root`.** Fallow reads each path of a config relative to the root of the run, so a rule written from a package named other files for a run from the monorepo root. Fix now writes rule paths relative to the analysis root, and for a config file in a directory above that root it writes nothing and reports `skip_reason: "config_above_root"`.
  (Closes [#6705](https://github.com/fallow-rs/fallow/issues/6705))
- **`fallow fix` keeps a file a module when it removes the last export.** A file without an `import` or `export` statement is a global script for TypeScript, so two fixed files that declared the same name failed with TS2451. Fix now appends `export {};` to such a JavaScript or TypeScript file. The `Remove unused export` quick fix of the language server does the same.
  (Closes [#6706](https://github.com/fallow-rs/fallow/issues/6706))
- **`auto_fixable` and the `fallow fix` output now agree.** Fix removes the `export` keyword of an unused type alias or interface. `export default <expression>`, `export * as name` and an export in a file type that fix does not edit report `auto_fixable: false`. Each other auto-fixable finding that fix leaves has an entry with `skipped: true` and `skip_reason: "no_safe_edit"` or `"post_edit_check"`. The step summary of a `fix` run in CI counts these entries as `skipped N other fix(es)`.
  (Closes [#6707](https://github.com/fallow-rs/fallow/issues/6707))
