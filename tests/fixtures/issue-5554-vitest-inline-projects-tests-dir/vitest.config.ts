import { defineConfig } from "vitest/config";
export default defineConfig({ test: { projects: [{ extends: true, test: { name: "a", environment: "edge-runtime", include: ["src/**/*.test.ts"] } }] } });
