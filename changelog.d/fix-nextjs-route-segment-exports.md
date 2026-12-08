### Fixed

- **`fallow dead-code` no longer reports `generateStaticParams` as unused in Next.js App Router route handlers.** Unified the Next.js App Router route-segment export tables (`PAGE_EXPORTS`, `LAYOUT_EXPORTS`, `ROUTE_EXPORTS`, and metadata routes) under one shared macro hierarchy so `route.ts` and `route.tsx` handlers inherit `generateStaticParams` and route-segment config exports.
