import { test } from "./fixtures";

test("opens the home page", async ({ pages }) => {
  new pages.Page(pages.label()).go();
});
