import { test } from "@playwright/test";
import { hydrate } from "./hydration";

test("home", () => hydrate());
