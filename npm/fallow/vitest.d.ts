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
 * The plugins of a test run that `fallow mutation test-run` starts: they let
 * the run write the dry-run facts of the mutation plan. An empty list in each
 * other run. Add the result to `plugins` of the Vitest config.
 */
export declare const fallowMutation: (
  options?: FallowMutationOptions,
) => unknown[] | Promise<unknown[]>;
