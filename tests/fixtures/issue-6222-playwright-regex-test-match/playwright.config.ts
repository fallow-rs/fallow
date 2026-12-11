import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./e2e",
  projects: [
    { name: "setup", testMatch: /auth\.setup\.ts/u },
    {
      name: "chromium",
      testMatch: /.*\.spec\.ts/u,
      testIgnore: [/.*\.mobile\.spec\.ts/u],
    },
  ],
});
