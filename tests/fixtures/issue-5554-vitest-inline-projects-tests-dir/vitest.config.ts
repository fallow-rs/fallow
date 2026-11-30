import { defineConfig } from "vitest/config";
export default defineConfig({ test: { projects: [{ extends: true, test: { name: "a", include: ["src/**/*.test.ts"] } }] } });
