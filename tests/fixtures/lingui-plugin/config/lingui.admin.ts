import { formatter } from "@lingui/format-json";

export default {
  sourceLocale: "en",
  locales: ["en"],
  format: formatter(),
  catalogs: [{ path: "src/admin/{locale}", include: ["src"] }],
};
