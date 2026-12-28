### Fixed

- **`fallow fix` keeps an export that a kept re-export reads through
  `export *`.** With `export { helper } from './barrel'` and
  `export * from './lib'` in the barrel, `fix` removed the `export` of `helper`
  in `lib` while it kept the re-export, so the fixed code did not load. The
  export now stays, with `skip_reason: "kept_re_export"`. This also covers
  several star levels, and renamed and type-only re-exports.
