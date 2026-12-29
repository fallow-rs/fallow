### Fixed

- **Audit catches new uses of unlisted packages and binaries in another file.** Editing a previous caller in the same change no longer hides the new use, while a net-zero move or package script rename stays inherited. Known limit: a removed caller (including one removed on merged `main`) offsets one unrelated new caller. (Closes [#7971](https://github.com/fallow-rs/fallow/issues/7971))
