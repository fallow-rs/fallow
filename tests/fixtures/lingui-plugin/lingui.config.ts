import { formatter } from "@lingui/format-po";
import { locales } from "./lib/locales";

export default {
  sourceLocale: "en",
  locales,
  format: formatter(),
  catalogs: [{ path: "src/locales/{locale}", include: ["src"] }],
};
