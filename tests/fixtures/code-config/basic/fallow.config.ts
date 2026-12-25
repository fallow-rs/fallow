export default async function config(ctx: {
  root: string;
  fs: { exists: (path: string) => Promise<boolean> };
}) {
  const ignorePatterns: string[] = [];
  if (await ctx.fs.exists("src/ignored-by-config.ts")) {
    ignorePatterns.push("src/ignored-by-config.ts");
  }
  return {
    ignorePatterns,
  };
}
