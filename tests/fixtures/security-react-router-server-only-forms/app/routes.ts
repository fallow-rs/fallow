import { route, type RouteConfig } from '@react-router/dev/routes'

export default [
	route('static-control', 'routes/static-control.tsx'),
	route('reexport-named', 'routes/reexport-named.tsx'),
	route('reexport-star', 'routes/reexport-star.tsx'),
	route('reexport-star-as', 'routes/reexport-star-as.tsx'),
	route('reexport-server-module', 'routes/reexport-server-module.tsx'),
	route('reexport-server-module-late', 'routes/reexport-server-module-late.tsx'),
	route('reexport-star-server-module', 'routes/reexport-star-server-module.tsx'),
	route('dynamic-in-component', 'routes/dynamic-in-component.tsx'),
	route('dynamic-in-helper', 'routes/dynamic-in-helper.tsx'),
	route('dynamic-server-module', 'routes/dynamic-server-module.tsx'),
	route('dynamic-in-loader', 'routes/dynamic-in-loader.tsx'),
	route('reexport-type', 'routes/reexport-type.tsx'),
	route('dynamic-ssr-false', 'routes/dynamic-ssr-false.tsx'),
	route('reexport-next-headers', 'routes/reexport-next-headers.tsx'),
	route('reexport-next-headers-other', 'routes/reexport-next-headers-other.tsx'),
	route('dynamic-next-headers', 'routes/dynamic-next-headers.tsx'),
	route('dynamic-next-headers-other', 'routes/dynamic-next-headers-other.tsx'),
] satisfies RouteConfig
