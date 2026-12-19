### Fixed

- **A run with a warm cache now sees a changed or repaired symbolic link.** Before, a run could show the results from before the change after somebody removed, repaired or redirected a link. Only a run with a new cache gave the correct result. Both runs now give the same result. (Closes [#6955](https://github.com/fallow-rs/fallow/issues/6955), [#7008](https://github.com/fallow-rs/fallow/issues/7008))
