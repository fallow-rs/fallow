### Fixed

- **`fallow dead-code` no longer flags `nyc.config.js` as an unused file.** The nyc plugin now treats `nyc.config.js`, `nyc.config.cjs` and `nyc.config.mjs` as always used, matching the config files nyc itself loads. Thanks [@tannn86](https://github.com/tannn86) for the patch.
