/** The options of {@link fallowMutation}. */
export interface FallowMutationOptions {
  /**
   * Accept a test run with the V8 or the Istanbul coverage provider. Its
   * coverage report of the planned files is then not valid, because it counts
   * the instrumented copies. Without it, a test run with coverage is a plain
   * run and gives no facts.
   */
  coverage?: boolean;
}

/**
 * One Vite plugin. The shape is the part of the Vite `Plugin` type that each
 * Vite version requires, so the result of {@link fallowMutation} fits the
 * `plugins` list of each Vitest config with no dependency on Vite here.
 */
export interface FallowMutationPlugin {
  name: string;
  // Other hooks of the Vite plugin API. A list of these plugins then also
  // takes a plugin of the project with its own hooks.
  [hook: string]: any;
}

/**
 * The plugins of a test run that `fallow mutation test-run` starts: they let
 * the run write the dry-run facts of the mutation plan. An empty list in each
 * other run. Add the result to `plugins` of the Vitest config.
 */
export declare const fallowMutation: (
  options?: FallowMutationOptions,
) => FallowMutationPlugin[] | Promise<FallowMutationPlugin[]>;
