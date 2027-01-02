### Fixed

- **`fallow security` reports the exact position of a sink in Vue, Svelte and
  Astro markup.** Every sink in one template expression or tag had the
  position of the tag or expression. Two hard-coded secrets in one expression
  then got the same `finding_id`, and `fallow security survivors` exited with
  code 2. Each sink now has its own line, column and `finding_id`, and a call
  in markup also gets a `stable_finding_id`. The `finding_id` of an existing
  candidate in markup changes one time. A `fallow-ignore-next-line` comment
  above the tag still applies to each sink in the tag.
  Thanks [@Gianlu1107](https://github.com/Gianlu1107)
  for the fix.
  (Closes [#8244](https://github.com/fallow-rs/fallow/issues/8244))
