### Fixed

- **Angular `unrendered-component` false positives on dialog and drawer components.** Abstain when an Angular component class is used as a runtime value outside `imports`, `declarations`, and `exports` of Angular decorator metadata (for example, passed to a modal, dialog, or drawer service), while continuing to flag components that appear only in metadata or type positions. Bumps `CACHE_VERSION` to `4114`. (Closes [#8210](https://github.com/fallow-rs/fallow/issues/8210))
