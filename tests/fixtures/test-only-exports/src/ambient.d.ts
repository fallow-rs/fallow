import type { AmbientShape } from "./lib";

declare global {
  interface Window { sample: AmbientShape }
}
