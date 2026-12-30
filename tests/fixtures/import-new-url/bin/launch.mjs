const { runCli } = await import(new URL("../src/cli.js", import.meta.url).href);
runCli();

const held = new URL("../src/held.js", import.meta.url);
const tools = await import(held.href);
tools.read();

const flags = await import(new URL("../src/flags.js", import.meta.url).toString());
register(flags);

await import(new URL("../src/missing.js", import.meta.url));

const gone = new URL("../src/gone.js", import.meta.url);
await import(gone);

export const alias = new URL("../src/alias.js", import.meta.url).pathname;
