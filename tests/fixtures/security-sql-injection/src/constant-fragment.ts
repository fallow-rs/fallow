// Negative (#5399): each raw fragment below resolves to a fixed literal.
import { sql } from "drizzle-orm";

export function dropIndex(table: string): unknown {
  if (table === "smart_search") {
    return sql.raw(`ALTER TABLE ${table} DROP INDEX clip_index`);
  }
  return null;
}

export function guardedIdentifier(table: string): unknown {
  if ("assets" === table) {
    return sql.raw(table);
  }
  return null;
}

export function orderBy(desc: boolean): unknown {
  const direction = desc ? "DESC" : "ASC";
  return sql.raw(direction);
}

export function localConst(): unknown {
  const column = "created_at";
  return sql.raw(column);
}
