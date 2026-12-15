import type { ZodIssue } from "zod";

export const describeFinding = (issue: ZodIssue): string =>
  `${issue.path.join(".")}: ${issue.message}`;
