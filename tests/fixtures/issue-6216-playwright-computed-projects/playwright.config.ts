import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: ".",
  projects: [
    ...(process.env.SMOKE ? [{ name: "smoke", testMatch: ["a/**/*.smoke.ts"] }] : []),
    ...shard([{ name: "chromium" }]),
  ],
});

declare function shard<T>(projects: T[]): T[];
