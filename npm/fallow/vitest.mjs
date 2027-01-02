/**
 * The Vitest entry of fallow: `fallowMutation()` gives the plugins that let
 * the test run of the project write the dry-run facts of a mutation plan.
 *
 * ```js
 * import { fallowMutation } from "fallow/vitest";
 * export default defineConfig({ plugins: [fallowMutation()] });
 * ```
 *
 * Without the plan variable that `fallow mutation test-run` sets, it gives
 * no plugin and loads no other module. With the variable, it loads the
 * plugin from the companion that the fallow binary installed for the plan,
 * so the plugin is always the code of the binary that reads the facts. This
 * file only reads the plan and imports that plugin.
 */
import { readFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";

/** The variable that names the plan file. */
const PLAN_ENV = "FALLOW_MUTATION_TEST_RUN";
/** The version of the plan file shape that this entry reads. */
const PLAN_FORMAT = 2;
/**
 * Vitest can evaluate the config more than once in one process. Each call
 * gives the same plugins, so the setup file and the reporter come in once.
 */
const PLUGINS_KEY = Symbol.for("fallow.mutation.testRunPlugins");

const warn = (message) => {
  process.stderr.write(`fallow: ${message}; the test run writes no mutation facts\n`);
};

const load = async (planPath, options) => {
  try {
    const plan = JSON.parse(await readFile(planPath, "utf8"));
    if (plan?.format !== PLAN_FORMAT) {
      warn(
        `the plan has format ${plan?.format}, and this fallow package reads format ${PLAN_FORMAT}. Use the same fallow version for the package and the command`,
      );
      return [];
    }
    const plugin = await import(pathToFileURL(plan.plugin).href);
    return plugin.testRunPlugins(plan, options);
  } catch (error) {
    warn(`cannot load the plan ${planPath}: ${error instanceof Error ? error.message : error}`);
    return [];
  }
};

/**
 * The plugins of a test run that `fallow mutation test-run` starts. An empty
 * list in each other run.
 *
 * `options.coverage: true` accepts a test run with the V8 or the Istanbul
 * coverage provider. Without it, a run with coverage is a plain run of the
 * project and gives no facts, because its coverage report would count the
 * instrumented copies of the planned files.
 *
 * @param {{ coverage?: boolean }} [options]
 * @returns {Array<unknown> | Promise<Array<unknown>>}
 */
export const fallowMutation = (options = {}) => {
  const planPath = process.env[PLAN_ENV];
  if (planPath === undefined || planPath === "") return [];
  if (!(globalThis[PLUGINS_KEY] instanceof Map)) {
    globalThis[PLUGINS_KEY] = new Map();
  }
  const cache = globalThis[PLUGINS_KEY];
  const key = `${planPath}\0${Boolean(options.coverage)}`;
  let promise = cache.get(key);
  if (promise === undefined) {
    promise = load(planPath, options).catch((error) => {
      if (cache.get(key) === promise) cache.delete(key);
      throw error;
    });
    cache.set(key, promise);
  }
  return promise;
};
