### Added

- **`fallow mutation --divergences` replays each stored recorded input on the base body and the head body of each `reverted-change` mutant.** The CLI flag requires changed scope, `--operators reverted-change` (or `mutation.operators`), and `--record-args values`, and `--plan` refuses it. Fallow replays each stored input for at most 50 functions, with 3 calls per side under a fixed clock and seed. A divergence shows the behavior change of that one function with the rest of the file at head when both sides stay stable and differ. Mixed calls, timeouts, a `ReferenceError` from a removed name, a module load that threw, or a non-function export count in `inputs_unstable`. JSON output adds optional `divergences`, `inputs_replayed`, and `inputs_unstable` fields to `reverted_changes.changes[]`, while `schema_version`, score, and exit codes stay unchanged.
  (Closes [#6000](https://github.com/fallow-rs/fallow/issues/6000))

### Fixed

- **The witness search for `reverted-change` survivors now runs each stored input and passes inputs that compare no behavior.** Before, the search replayed only the first 3 stored inputs, so a change on a later input gave a false `no_difference_found` outcome. A base body that reads a name that the head file removed threw only in the head file, and that throw gave a false `unprotected` outcome. Now the search runs each stored input. It passes an input whose base body reads a removed name or whose module load threw, so a later input can still give a witness. Otherwise the outcome stays `survived`.
