import { guarded } from "./other-library";

declare const schema: never;

export const run = guarded.input(schema).mutation(({ input }) => {
  eval(input.code);
});
