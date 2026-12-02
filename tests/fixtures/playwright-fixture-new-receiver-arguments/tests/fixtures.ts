import { test as base } from "@playwright/test";
import { Pages } from "../src/pages";

export const test = base.extend<{ pages: Pages }>({
  pages: async ({}, use) => {
    await use(new Pages());
  },
});
