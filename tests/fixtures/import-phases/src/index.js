import source mod from "./static-source.js";
import defer * as ns from "./mod.js";

const other = await import.source("./dynamic-source.js");
const lazy = await import.defer("./lazy.js");
ns.run(mod);
lazy.start(other);
