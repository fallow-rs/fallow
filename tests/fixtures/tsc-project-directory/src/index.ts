import { Engine } from "./core/engine";
import { util } from "./shared/util";

export const value = new Engine() ? util : 0;
