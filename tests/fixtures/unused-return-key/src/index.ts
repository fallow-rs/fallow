import { getStats } from "./stats.ts";
import { createTable } from "./table.ts";

const { total, average } = getStats([3, 1, 2]);
console.log(total, average);

const table = createTable(["a", "b"]);
console.log(table.getRow(0));
