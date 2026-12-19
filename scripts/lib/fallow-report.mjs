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

const findingRows = (section, name) => {
  if (!Array.isArray(section?.findings)) throw new Error(`${name} has no findings array`);
  if (!section.findings.every(isFindingRow)) {
    throw new Error(`${name} has a finding without a rule or details`);
  }
  const total = section.summary?.total_findings;
  if (total !== section.findings.length) {
    throw new Error(
      `${name} has ${section.findings.length} findings, but summary.total_findings is ${total}`,
    );
  }
  return section.findings;
};

/**
 * The `findings` rows of one fallow JSON report. Throws when the report has
 * another kind or protocol version, when a row has no rule or details, or
 * when the row count differs from `summary.total_findings`. A report in an
 * unknown shape therefore never reads as a report without findings.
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

/**
 * The details of each styling finding in a `health` or `audit` report. A
 * styling finding repeats its rule in `code`; other health findings do not.
 */
export const fallowStylingFindings = (report) =>
  healthRows(report)
    .filter(({ rule, details }) => details.code === rule)
    .map(({ details }) => details);
