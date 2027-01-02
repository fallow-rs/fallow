### Fixed

- **Vue `v-for` destructuring keys and sibling loop or slot variables no longer hide `absent-component-prop` findings.** Template extraction now parses bound identifiers instead of property keys and scopes `v-for` and `v-slot` bindings to the element subtree while keeping shadowed descendants conservative. (Closes [#8228](https://github.com/fallow-rs/fallow/issues/8228))
- **Vue static SVG and MathML tags and HTML-encoded native `:is` selectors no longer hide `absent-component-prop` findings.** `<component is>` and `<component :is>` now decode HTML character references in attribute values and recognize Vue's full HTML, SVG, and MathML native tag sets. (Closes [#8229](https://github.com/fallow-rs/fallow/issues/8229))
