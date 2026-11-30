import { defineConfig, defineProject } from "vitest/config";

const unitTestProject = { test: { name: "unit", include: ["src/**/*.test.ts"] } };
const browserTestProject = {
  test: {
    name: "browser",
    include: ["src/**/*.browser.ts"],
    setupFiles: ["./test/browserSetup.ts"],
  },
};

const namesUnitTest: boolean | undefined = undefined;
const namesBrowserTest: boolean | undefined = undefined;

export default defineConfig({
  test: {
    projects: [
      ...(namesUnitTest === false ? [] : [defineProject(unitTestProject)]),
      ...(namesBrowserTest === false ? [] : [defineProject(browserTestProject)]),
    ],
  },
});
