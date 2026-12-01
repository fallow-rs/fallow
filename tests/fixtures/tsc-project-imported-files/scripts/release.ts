import { Releaser, logRecentCommits } from "./releaseUtils";
import { sampleFlag } from "./fixtures/sample";
import type { ReleaseType } from "./types";

export const releaseEntryFlag = true;

const kind: ReleaseType = "patch";
logRecentCommits(kind);
new Releaser().run();
void sampleFlag;

void import("./loaded");
