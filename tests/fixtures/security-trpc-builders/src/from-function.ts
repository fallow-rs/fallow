import { withPermission } from "./trpc";

declare const schema: never;

export const run = withPermission("run").input(schema).mutation(({ input }) => {
  eval(input.code);
});
