export default async (ctx: {
  workspaces: readonly { name: string; root: string }[];
  fs: { glob(pattern: string): Promise<string[]> };
}) => {
  const workers = await ctx.fs.glob("packages/*/src/*.worker.ts");
  return {
    framework: [
      {
        name: "fixture-workers",
        resolve: async () => ({
          entryPoints: workers,
        }),
      },
    ],
    rulePacks: [
      {
        version: 1,
        name: "fixture-imports",
        rules: [
          {
            id: "no-effect-run-sync",
            kind: "banned-import",
            specifiers: ["effect"],
            denyNames: ["runSync"],
            matchSubpaths: false,
            message: "Use Effect.runPromise instead of runSync.",
          },
        ],
      },
    ],
  };
};
