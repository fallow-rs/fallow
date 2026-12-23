### Fixed

- **A root-relative script that exists is no longer an unresolved import.** An HTML page can load a script in a language that Fallow does not parse, such as `<script src="/src/main.tsrx">`. Fallow reported the path as `unresolved-import` although the file exists. It now accepts the file, as it does for a relative path. A path without a file is still reported. (Closes [#7391](https://github.com/fallow-rs/fallow/issues/7391))
