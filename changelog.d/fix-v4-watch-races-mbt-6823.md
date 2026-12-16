### Fixed

- `fallow watch` runs a full analysis when the project directory returns after
  a brief disappearance. If watching a new config directory fails, analysis
  and file filtering both keep using the previous configuration. [#6823](https://github.com/fallow-rs/fallow/issues/6823)
