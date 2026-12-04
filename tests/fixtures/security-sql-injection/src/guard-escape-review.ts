// Positive (#5399): each value below can carry caller input, so each raw
// fragment must fire.
import { sql } from "drizzle-orm";

export function outerConst(): (p: string) => unknown {
  const column = "created_at";
  return function inner(p: string): unknown {
    if (p) {
      var column = p;
    }
    return sql.raw(column);
  };
}

export function wrappedWrite(table: string, input: string): unknown {
  if (table === "smart_search") {
    (table as string) = input;
    return sql.raw(table);
  }
  return null;
}

export function closureWrite(table: string, input: string): unknown {
  const set = (value: string): void => {
    table = value;
  };
  if (table === "smart_search") {
    set(input);
    return sql.raw(table);
  }
  return null;
}

export function writeInTest(table: string, input: string): unknown {
  if (table === "smart_search" && (table = input)) {
    return sql.raw(table);
  }
  return null;
}
