### Fixed

- **`fallow security` no longer reports a redirect to a literal same-origin path.**
  Before, the `open-redirect`, `nextjs-open-redirect`, `react-router-open-redirect` and `remix-open-redirect` rows reported a target such as `` `/o/${orgUrl}` ``.
  A target that starts with `/` and one literal character other than `/` or `\` stays on the current origin.
  Now these rows skip such a target, also through a `const` binding.
  A target with a dynamic first character, such as `` `/${slug}` ``, is still reported, because the value can start with `/` and make the target protocol-relative.
  The `ssrf` row is not changed.
  (Closes [#5398](https://github.com/fallow-rs/fallow/issues/5398))
