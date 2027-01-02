import { defineConfig, defineWorker } from "cf/config";

export default defineConfig({
  worker: defineWorker({ name: "rooms", compatibilityDate: "2026-11-17", entrypoint: "./handler.ts" }),
});
