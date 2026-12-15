// These oracles run against historical checkouts. Derive their Cargo and
// Rust names from the directory in those revisions.
import { join } from "node:path";

const directory = "api";
const packageName = `fallow-${directory}`;
export const legacyApi = {
  src: join("crates", directory, "src"),
  package: packageName,
  module: packageName.replaceAll("-", "_"),
};
