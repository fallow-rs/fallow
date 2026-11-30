import { defineConfig } from "vite-plus";
import { isExternal, shouldBundle } from "./src/externals.ts";

export { shouldBundle };

export const sharedAlias = { "@lib": "./src" };

export default defineConfig({
  build: {
    rollupOptions: {
      external: (id: string) => isExternal(id) || !shouldBundle(id),
    },
  },
});
