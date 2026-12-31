import { describe, total } from "./lib.ts";

console.log(describe({ name: "One", source: "web" }));
console.log(describe({ name: "Two", source: "mobile" }));
console.log(total({ net: 100, currency: "EUR" }), total());
