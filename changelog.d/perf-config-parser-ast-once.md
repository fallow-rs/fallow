### Performance

- **Vite, Vitest, Nuxt and Jest now parse a config once per plugin.** Each plugin reads all fields from the same syntax tree. Workspaces with the same plugin globs share compiled matchers even when the rules differ in order.
