### Fixed

- **Credit bundled dependencies from private or unnamed workspaces.** Unused-dependency analysis now follows resolved runtime source edges from bundled consumer workspaces into private or unnamed workspaces. It credits runtime third-party imports in reached files unless the owning workspace declares them only in `devDependencies`. Unbundled consumers, published sibling workspaces, unreachable files, and type-only or macro-only imports receive no cross-workspace credit.
