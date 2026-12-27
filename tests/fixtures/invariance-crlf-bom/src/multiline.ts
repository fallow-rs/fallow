/**
 * Multi-line JSDoc block before an export to test line-number stability
 * across LF, CRLF, and UTF-8 BOM encodings.
 */
export function formatLines(): string {
  return `line one
line two
line three`;
}

// fallow-ignore-next-line unused-export
const internalOnly = 1;

export enum Mode {
  Fast = "fast",
  Unused = "unused",
}

export function unusedAfterMultiline(): number {
  return internalOnly + Mode.Fast.length;
}
