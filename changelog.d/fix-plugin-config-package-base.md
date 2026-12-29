### Fixed

- **A tool config in a workspace package now names files of that package.** When only the root
  `package.json` declared the tool, Fallow read `entry: './client/main.js'` in
  `packages/a/webpack.config.js` from the root of the repository. It then reported
  `packages/a/client/main.js` as an unused file. The fix applies to webpack, Rspack, Rsbuild,
  Rollup, Rolldown, Vite, Astro, Cypress, Drizzle, TypeORM, Eleventy, Expo Router, GraphQL Code
  Generator, Jasmine, tsd, AdonisJS, Docusaurus, TanStack Router, Tailwind CSS, Markdoc and
  Lunaria. An Nx project with only a `project.json` is a package too. Fallow can now report a file
  at the root that only such a config kept in use.
