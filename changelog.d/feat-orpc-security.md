### Added

- **`fallow security` recognizes oRPC procedures.** The `input` of a `.handler(({ input }) => ...)` callback is now an untrusted source in a project that declares `@orpc/server`. Contract-first handlers are included. A candidate in such a handler ranks as source-backed and names the oRPC input. The attack surface lists the `.input(schema)` in the call chain of the handler as an observed validation control. A schema in a separate contract file is not listed. (Closes [#6751](https://github.com/fallow-rs/fallow/issues/6751))

### Fixed

- **The attack surface lists the `.input(schema)` control of a tRPC procedure that imports its builder from another file.** Before, the file itself had to import `@trpc/server`, so most routers showed no control. The parse cache version changes, so the first run after the update is a cold run.
- **`fallow security` finds the source of more destructured handler parameters.** A local that a default, array or rest pattern binds from `input` or `formData`, such as `({ input: { id } = {} }) => ...`, now counts as untrusted input.
- **A member read such as `trpc.input` or `graphql.args` no longer counts as framework input.** The name of an internal source matched ordinary code.
