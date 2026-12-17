import { impactClosure, project, type ProjectReport, security } from "../../index.js";

async function consume(file: string, summary: boolean) {
  const full = await security({ files: [file] });
  const counts = await security({ summary: true });
  const either = await security({ summary });
  const info = await project({ sections: ["files", "entry_points"] });
  const mixed: ProjectReport = await project({ sections: ["boundaries", "files"] });
  const projectKind: "project-info" | "list-boundaries" = mixed.kind;
  if (mixed.kind === "list-boundaries") {
    const files: string[] | undefined = mixed.files;
    void [mixed.boundaries.configured, files];
  } else {
    // @ts-expect-error Only list-boundaries reports include boundaries.
    void mixed.boundaries;
  }
  const trace = await impactClosure({ file, production: true });
  const kind: "trace" = trace.kind;
  void [
    full.findings[0]?.rule,
    counts.summary.security_findings,
    either.gate_outcomes,
    projectKind,
    info.files?.length,
    info.entry_points?.[0]?.path,
    trace.affected_not_shown,
    kind,
  ];
  // @ts-expect-error A summary omits individual findings.
  void counts.findings;
  // @ts-expect-error Select the file list with sections.
  await project({ files: true });
  // @ts-expect-error Impact closure follows consumers across all workspaces.
  await impactClosure({ file, workspace: ["app"] });
  // @ts-expect-error Impact closure requires one file.
  await impactClosure({ files: [file] });
  // @ts-expect-error Security accepts a file list.
  await security({ file });
  // @ts-expect-error Security reads production mode from the project config.
  await security({ production: false });
  // @ts-expect-error Project information has no change filter.
  await project({ changedSince: "HEAD" });
  // @ts-expect-error The dependency closure has no explanation mode.
  await impactClosure({ file, explain: true });
}
void consume;
