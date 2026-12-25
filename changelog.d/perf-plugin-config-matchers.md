### Performance

- **Fallow finds plugin config files faster in a monorepo.** It prepares the
  config file patterns of a plugin only when a package uses that plugin, and
  all packages share them.
