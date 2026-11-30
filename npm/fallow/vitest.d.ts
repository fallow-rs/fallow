/**
 * The plugins of a test run that `fallow mutation test-run` starts: they let
 * the run write the dry-run facts of the mutation plan. An empty list in each
 * other run. Add the result to `plugins` of the Vitest config.
 */
export declare const fallowMutation: () => unknown[] | Promise<unknown[]>;
