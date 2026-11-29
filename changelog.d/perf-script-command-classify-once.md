### Performance

- **Entry point discovery reads the commands of package scripts with less work.** To find whether a command runs its file arguments as modules, fallow sorted the arguments of the command into entry kinds a second time. Now it uses the kinds that it found for the file arguments. The scan of the package scripts uses about 13% fewer instructions. The entry points stay the same.
  (Closes [#5493](https://github.com/fallow-rs/fallow/issues/5493))
