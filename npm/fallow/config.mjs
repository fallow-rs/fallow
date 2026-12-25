/**
 * Identity helpers for authoring JavaScript and TypeScript Fallow configs.
 *
 * These helpers perform zero mutation and return their argument unchanged so
 * `fallow.config.{ts,mts,js,mjs}` files get full TypeScript autocomplete
 * without runtime overhead.
 */

export function defineConfig(config) {
  return config;
}

export function definePlugin(plugin) {
  return plugin;
}

export function defineRule(rule) {
  return rule;
}
