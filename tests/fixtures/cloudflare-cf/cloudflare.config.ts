import { defineConfig } from "cf/config";
import * as entrypoint from "./src/api.ts" with { type: "cf-worker" };

export default defineConfig({
  worker: { name: "api", compatibilityDate: "2026-11-17", entrypoint },
});
