### Fixed

- **`unrendered-component` no longer reports an Angular component that code opens as a class value.** An example is `dialog.open(MyDialog)` or `modal.create({ nzContent: MyModal })`. A class that the project only lists in `imports`, `declarations` or `exports` of Angular metadata, or only uses in a type or a test, is still reported. The parse cache version is now `4114`, so the first run after the upgrade is a cold run. (Closes [#8210](https://github.com/fallow-rs/fallow/issues/8210))
