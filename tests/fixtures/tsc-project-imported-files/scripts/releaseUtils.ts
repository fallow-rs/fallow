import { formatTag } from "./format";

export function logRecentCommits(kind: string): void {
  void formatTag(kind);
}

export function unusedReleaseHelper(): void {}

export class Releaser {
  run(): void {}

  unusedStep(): void {}
}

export default function unusedReleaseDefault(): void {}
