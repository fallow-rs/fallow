import { load } from "./other";
import { run as unvalidated } from "./unvalidated";
import { run as validated } from "./validated";

export const router = { load, unvalidated, validated };
