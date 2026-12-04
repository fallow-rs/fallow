// Positive (#5399): the equality guard does not fix the value in these
// branches, so each raw fragment must fire.
import { sql } from "drizzle-orm";

export function reassignedInGuard(table: string, input: string): unknown {
  if (table === "smart_search") {
    table = input;
    return sql.raw(table);
  }
  return null;
}

export function elseBranch(table: string): unknown {
  if (table === "smart_search") {
    return null;
  } else {
    return sql.raw(table);
  }
}

export function looseGuard(table: string): unknown {
  if (table !== "smart_search") {
    return sql.raw(table);
  }
  return null;
}

export function guardInClosure(table: string): () => unknown {
  if (table === "smart_search") {
    return () => sql.raw(table);
  }
  return () => null;
}

export function loopWrite(table: string, inputs: string[]): unknown {
  if (table === "smart_search") {
    for (table of inputs) {
      return sql.raw(table);
    }
  }
  return null;
}
