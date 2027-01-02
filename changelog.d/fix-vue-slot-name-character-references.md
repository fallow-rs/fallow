### Fixed

- **`absent-component-slot` no longer reports a filled Vue slot whose name contains an HTML character reference.** `<slot name="r&amp;d">` and `<slot name="row&#45;label">` now match `#r&d` and `#row-label`, and a finding shows the decoded name. Fallow gives no finding for a slot name with a reference that it cannot decode. The next run after the upgrade is a cold run, because the parse cache version changes. (Closes [#8233](https://github.com/fallow-rs/fallow/issues/8233))
