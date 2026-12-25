import { runSync, Effect } from "effect";
import { Schema } from "effect/Schema";

export const start = () => [runSync, Effect, Schema];
