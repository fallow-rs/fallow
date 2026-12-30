### Fixed

- **`fallow dead-code` no longer reports a React Router or Remix loader key as
  unused when the route module reads it through its component props.** The route
  component, `ErrorBoundary` or `HydrateFallback` can destructure `loaderData`
  in its parameter or read `props.loaderData.key`.
- **The same rule reports no keys for a route module that hands its loader data
  on**, because the receiver can then read every key. Examples are
  `<View {...loaderData} />`, `value={data}`, a call argument, an array item, an
  object property, a returned value and `data ?? {}`. A direct condition, such
  as `{data && <View item={data.item} />}`, and the dependency list of a React
  hook such as `useEffect` hand nothing on. A default component from another
  module, such as `export { default } from './page'`, also gets the data.
  `useRouteLoaderData()`, a renamed or destructured argument of `meta()`, class
  components, a component that is not the first argument of its wrapper call,
  and other reads in another module are not covered.
