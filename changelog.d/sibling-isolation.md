### Fixed

- **`absent-component-prop` no longer goes silent because of one unrelated React, Svelte, Astro or Nuxt file.**
  A `<this.props.icon />` tag or a `<React.Fragment>` tag without an import hid the findings of
  every component in the project. A `<svelte:component>` or `<svelte:element>` tag hid the findings
  of every Svelte component, and an `is` attribute in an Astro file did the same for Astro. In a Nuxt
  project, `addRouteMiddleware(name, handler, { global: true })` hid the findings of every Vue
  component, also for `absent-component-slot` and `absent-component-listener`. Fallow now skips only
  the components that such code can render. The parse cache rebuilds once after the upgrade.
