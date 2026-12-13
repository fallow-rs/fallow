import { formatter } from "@lingui/format-po";
import { locales } from "./lib/locales";

export default {
  sourceLocale: "en",
  locales,
  format: formatter(),
  runtimeConfigModule: ["@app/i18n-runtime", "i18n"],
  catalogs: [{ path: "src/locales/{locale}", include: ["src"] }],
};
