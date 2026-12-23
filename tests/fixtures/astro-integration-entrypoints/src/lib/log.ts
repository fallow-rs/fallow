// A function of another library that has the name of an Astro function.
const queue = { addMiddleware: (options: { entrypoint: string }) => options };
queue.addMiddleware({ entrypoint: './src/lib/not-astro.ts' });
