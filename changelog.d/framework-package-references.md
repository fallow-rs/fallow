### Fixed

- **Keep packages and exports that frameworks load by name or path.** Fallow
  follows imports in Docusaurus Markdown pages. It recognizes native Capacitor
  plugins, Prisma seed commands, Netlify build plugins, Express view engines
  and local paths through `node_modules`. Fallow refreshes the parse cache
  to include these package references.
