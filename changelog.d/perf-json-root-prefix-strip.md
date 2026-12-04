### Performance

- **The JSON output makes paths relative faster.** The walk that removes the project root from each JSON string now prepares the root once per report. A string that does not hold the root, for example a source fragment of a clone group, costs one substring search and no allocation. The output does not change. (Refs [#5771](https://github.com/fallow-rs/fallow/issues/5771))
