### Fixed

- **`fallow audit` no longer drops base boundary-edge and cycle keys outside the focus set.** Base passes now capture boundary-edge and circular-dependency keys before focus filtering, so a boundary crossing or cycle from an inherited base (or an unchanged base file) stays inherited when the crossing moves to a different file in the same zone pair. ([#6105](https://github.com/fallow-rs/fallow/issues/6105))
