import { base } from "./base";

export const run = base.route({ method: "POST" }).handler(async ({ input, context }) => {
  eval(input.code);
  return context.user;
});
