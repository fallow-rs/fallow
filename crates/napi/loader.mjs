// ES module entry of the package. Node cannot find named exports in
// loader.js because it assigns `module.exports` from the native binding at
// run time. This file lists each binding function as a named export. All
// exports come from the one CommonJS instance of loader.js.
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const binding = require("./loader.js");

export const { analyze, audit, guard, impactClosure, inspect, project, security, similarCode } =
  binding;
export default binding;
