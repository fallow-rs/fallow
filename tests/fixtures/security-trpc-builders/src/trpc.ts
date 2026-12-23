import { initTRPC } from "@trpc/server";

const t = initTRPC.create();

export const publicProcedure = t.procedure;

export const withPermission = (permission: string) =>
  publicProcedure.use(({ next }) => next({ ctx: { permission } }));
