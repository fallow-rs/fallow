const REPORT_PROTOCOL_VERSION = 1;

const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

const isFindingRow = (row) =>
  isObject(row) && typeof row.rule === "string" && row.rule !== "" && isObject(row.details);

const assertReport = (report, kind) => {
  if (!isObject(report)) throw new Error("the fallow report is not a JSON object");
  if (report.kind !== kind) {
    throw new Error(`the fallow report has kind ${report.kind}, expected ${kind}`);
  }
  if (report.protocol_version !== REPORT_PROTOCOL_VERSION) {
    throw new Error(
      `the fallow report has protocol_version ${report.protocol_version}, expected ${REPORT_PROTOCOL_VERSION}`,
    );
  }
};

const assertTotal = (name, findings, field, total) => {
  if (total !== findings.length) {
    throw new Error(`${name} has ${findings.length} findings, but ${field} is ${total}`);
  }
};

const assertRuleCounts = (name, findings, byRule) => {
  const counts = Object.entries(Object.groupBy(findings, ({ rule }) => rule)).map(
    ([rule, rows]) => [rule, rows.length],
  );
  const matches =
    isObject(byRule) &&
    Object.keys(byRule).length === counts.length &&
    counts.every(([rule, count]) => byRule[rule] === count);
  if (!matches) throw new Error(`${name} has findings that differ from summary.by_rule`);
};

const findingRows = (section, name) => {
  if (!Array.isArray(section?.findings)) throw new Error(`${name} has no findings array`);
  if (!section.findings.every(isFindingRow)) {
    throw new Error(`${name} has a finding without a rule or details`);
  }
  const { findings, summary } = section;
  assertTotal(name, findings, "summary.total_findings", summary?.total_findings);
  // Only some report kinds repeat the total at the root.
  if (section.total_findings !== undefined) {
    assertTotal(name, findings, "total_findings", section.total_findings);
  }
  assertRuleCounts(name, findings, summary.by_rule);
  return findings;
};

/**
 * The `findings` rows of one fallow JSON report. Throws when the report has
 * another kind or protocol version, when a row has no rule or details, or
 * when the rows differ from the totals or from `summary.by_rule`. A report in
 * an unknown shape therefore never reads as a report without findings.
 */
export const fallowFindings = (report, kind) => {
  assertReport(report, kind);
  return findingRows(report, "the fallow report");
};

const healthRows = (report) => {
  if (report?.kind !== "audit") return fallowFindings(report, "health");
  assertReport(report, "audit");
  // An audit without changed files runs no analysis and has no sections.
  if (report.changed_files_count === 0 && report.health === undefined) return [];
  return findingRows(report.health, "the health section of the fallow report");
};

const isStylingRow = ({ rule, details }) => {
  if (!rule.startsWith("css-")) return false;
  if (details.code !== rule) throw new Error(`a ${rule} finding has code ${details.code}`);
  return true;
};

/**
 * The details of each styling finding in a `health` or `audit` report. Each
 * styling rule starts with `css-`, and the finding repeats it in `code`.
 */
export const fallowStylingFindings = (report) =>
  healthRows(report)
    .filter(isStylingRow)
    .map(({ details }) => details);
