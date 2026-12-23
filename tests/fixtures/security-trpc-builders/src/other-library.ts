export const guarded = {
  input: (_schema: unknown) => ({
    mutation: (run: (args: { input: { code: string } }) => void) => run,
  }),
};
