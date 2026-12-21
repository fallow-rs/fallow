### Fixed

- **Credit bundled dependencies from private or unnamed workspaces imported via source edges.** Unused-dependency analysis now follows resolved runtime source edges from a consumer workspace into private or unnamed workspaces. It credits third-party packages imported by those reached files unless the owning workspace declares them only in `devDependencies`. Published sibling workspaces and externalizing consumers remain separate and receive no cross-workspace credit.
