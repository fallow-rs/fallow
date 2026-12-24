### Fixed

- **Fallow supports a Mintlify site in a folder without a `package.json`.**
  Fallow reported the pages of such a site as unused files, and it reported an
  import such as `/snippets/note.mdx` as unresolved. A `docs.json` or
  `mint.json` with a Mintlify `$schema` now activates the Mintlify plugin, and
  such an import resolves from the folder of that config. The scripts that
  Mintlify loads from this folder now also count as used. A stylesheet or a
  script that `.mintignore` excludes does not.
  (Closes [#7216](https://github.com/fallow-rs/fallow/issues/7216))
