export { isDirectInvocation } from "./lib/cli-entry.mjs";

export const runCliMain = (main) => {
  try {
    process.exitCode = main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
};
