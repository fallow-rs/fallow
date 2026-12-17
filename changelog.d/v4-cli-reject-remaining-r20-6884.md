### Breaking

- **Shared analysis options now require a command that uses them.** For example, `fallow trace --dependency` rejects `--workspace` because the trace covers the whole project. Invalid combinations exit 2 before the command runs. Preview script and CI changes with `fallow migrate v4`. The preview also flags production options that take effect under [#6894](https://github.com/fallow-rs/fallow/issues/6894). [#6884](https://github.com/fallow-rs/fallow/issues/6884)
