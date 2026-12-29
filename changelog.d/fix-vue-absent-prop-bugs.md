### Fixed

- **Vue `absent-component-prop` no longer abstains on plain template text or unrelated bindings.** Fallow now scopes Vue template shadowing checks to `v-for` and `v-slot` bindings that declare the imported component name.
  (Closes [#7896](https://github.com/fallow-rs/fallow/issues/7896))
- **Vue built-in tags and unrelated unresolved tags no longer hide `absent-component-prop` across the project.** Fallow now ignores unimported Vue built-in components such as `<Transition>` and constrains unresolved Vue tags to matching component names.
  (Closes [#7902](https://github.com/fallow-rs/fallow/issues/7902))
- **Native-only `<component is>` selectors in Vue no longer hide unrelated `absent-component-prop` findings.** Fallow now recognizes static and conditional `<component is>` values that resolve only to standard HTML or SVG tags.
  (Closes [#7903](https://github.com/fallow-rs/fallow/issues/7903))
- **Vue `absent-component-prop` now tracks bare template reads and static member reads accurately for local props interfaces.** Fallow credits only the read prop key instead of skipping bare reads or crediting unread sibling keys.
  (Closes [#7904](https://github.com/fallow-rs/fallow/issues/7904))
- **Static `props.<key>` reads in Vue templates no longer suppress `absent-component-prop` and `unused-component-prop`.** Fallow now triggers whole-object abstention only when the template uses the props object as a whole value, such as `JSON.stringify(props)` or `v-bind="props"`.
  (Closes [#7905](https://github.com/fallow-rs/fallow/issues/7905))
