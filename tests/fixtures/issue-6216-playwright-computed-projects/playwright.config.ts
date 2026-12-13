import { defineConfig } from "@playwright/test";

function shard<T>(projects: T[]): T[] {
  return projects;
}

export default defineConfig({
  testDir: ".",
  projects: [
    ...(process.env.SMOKE ? [{ name: "smoke", testMatch: ["smoke/**/*.smoke.ts"] }] : []),
    ...shard([{ name: "chromium" }]),
  ],
});
