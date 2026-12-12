import { start } from "./aliased-require";
import { local } from "./key-name-local";
import * as shadowedImport from "./shadowed-import";
import * as shadowedRequire from "./shadowed-require";
import * as shadowedWrapped from "./shadowed-wrapped";
import Split from "./split.vue";

export const all = [start, local, shadowedImport, shadowedRequire, shadowedWrapped, Split];
