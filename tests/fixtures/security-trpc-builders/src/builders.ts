import { publicProcedure } from "./trpc";

export const guarded = publicProcedure.use(({ next }) => next());
