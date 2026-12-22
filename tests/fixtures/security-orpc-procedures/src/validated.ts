import { base } from "./base";

declare const schema: never;

export const run = base
  .input(schema)
  .output(schema)
  .handler(async ({ input: { code } }) => {
    eval(code);
  });
