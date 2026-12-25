use std::io;
use std::path::Path;

use super::{DOMAIN_PACKAGES, pascal_case, write_file};

pub(super) fn write_domain_packages(root: &Path) -> io::Result<()> {
    for (index, domain) in DOMAIN_PACKAGES.iter().enumerate() {
        write_domain_package(root, domain, index)?;
    }
    Ok(())
}

fn write_domain_package(root: &Path, domain: &str, index: usize) -> io::Result<()> {
    let dir = format!("packages/{domain}");
    let type_name = pascal_case(domain);
    write_file(
        root,
        &format!("{dir}/package.json"),
        format!(
            r#"{{
  "name": "@mono/{domain}",
  "private": true,
  "type": "module",
  "main": "src/index.ts",
  "exports": {{ ".": "./src/index.ts" }},
  "scripts": {{
    "build": "tsc -b",
    "lint": "eslint .",
    "test": "vitest run"
  }},
  "dependencies": {{
    "@mono/api-client": "workspace:*",
    "@mono/shared-utils": "workspace:*"
  }},
  "devDependencies": {{
    "eslint": "9.20.0",
    "typescript": "5.8.0",
    "vitest": "3.0.0"
  }}
}}
"#
        ),
    )?;
    write_file(
        root,
        &format!("{dir}/tsconfig.json"),
        r#"{
  "extends": "../tsconfig/tsconfig.base.json",
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "@/*": ["./src/*"],
      "@mono/shared-utils": ["../shared-utils/src/index.ts"],
      "@mono/api-client": ["../api-client/src/index.ts"]
    }
  },
  "references": [{ "path": "../shared-utils" }, { "path": "../api-client" }],
  "include": ["src"]
}
"#,
    )?;
    write_file(
        root,
        &format!("{dir}/src/index.ts"),
        format!(
            r#"export * from "./model";
export {{ {type_name}Service, create{type_name}Service }} from "./service";
export * from "./validators";
export * from "./handlers";
export {{ selectActive{type_name}Ids }} from "./hooks";
"#
        ),
    )?;
    write_file(
        root,
        &format!("{dir}/src/model.ts"),
        format!(
            r#"export type {type_name}Status = "active" | "paused" | "archived";

export interface {type_name}Record {{
  id: string;
  tenantId: string;
  label: string;
  weight: number;
  status: {type_name}Status;
  tags: string[];
}}

export interface {type_name}Summary {{
  domain: string;
  activeCount: number;
  totalWeight: number;
}}

export type Unused{type_name}Draft = {{
  note: string;
}};
"#
        ),
    )?;
    write_file(
        root,
        &format!("{dir}/src/service.ts"),
        format!(
            r#"import {{ indexBy, normalizeIdentifier }} from "@mono/shared-utils";
import {{ computeBackoffMs }} from "@mono/api-client";
import type {{ {type_name}Record, {type_name}Summary }} from "./model";
import {{ validate{type_name}Payload }} from "./validators";

export class {type_name}Service {{
  private readonly records: Map<string, {type_name}Record>;

  constructor(initial: readonly {type_name}Record[]) {{
    const indexed = indexBy(initial, (item) => normalizeIdentifier(item.id));
    this.records = new Map(Object.entries(indexed));
  }}

  summarize(): {type_name}Summary {{
    let activeCount = 0;
    let totalWeight = 0;
    for (const record of this.records.values()) {{
      if (record.status === "active") {{
        activeCount += 1;
        totalWeight += record.weight;
      }}
    }}
    return {{ domain: "{domain}", activeCount, totalWeight }};
  }}

  upsert(candidate: {type_name}Record): string[] {{
    const issues = validate{type_name}Payload(candidate);
    if (issues.length > 0) {{
      return issues;
    }}
    const retryDelay = computeBackoffMs({index} % 3, {{
      maxAttempts: 4,
      baseDelayMs: 50,
      maxDelayMs: 800,
    }});
    if (retryDelay >= 0) {{
      this.records.set(normalizeIdentifier(candidate.id), candidate);
    }}
    return [];
  }}
}}

export function create{type_name}Service(seed: readonly {type_name}Record[]): {type_name}Service {{
  return new {type_name}Service(seed);
}}

export function unused{type_name}Export(value: number): number {{
  return value + {index};
}}
"#
        ),
    )?;

    // Exact duplicate block on even packages, near-duplicate block on odd packages.
    let validator_source = if index.is_multiple_of(2) {
        format!(
            r#"import {{ requireNonEmpty, requirePositive }} from "@mono/shared-utils";
import type {{ {type_name}Record }} from "./model";

export function validate{type_name}Payload(record: {type_name}Record): string[] {{
  const errors: string[] = [];
  const idIssue = requireNonEmpty("id", record.id);
  if (idIssue) {{
    errors.push(`${{idIssue.field}}:${{idIssue.code}}`);
  }}
  const tenantIssue = requireNonEmpty("tenantId", record.tenantId);
  if (tenantIssue) {{
    errors.push(`${{tenantIssue.field}}:${{tenantIssue.code}}`);
  }}
  const labelIssue = requireNonEmpty("label", record.label);
  if (labelIssue) {{
    errors.push(`${{labelIssue.field}}:${{labelIssue.code}}`);
  }}
  const weightIssue = requirePositive("weight", record.weight);
  if (weightIssue) {{
    errors.push(`${{weightIssue.field}}:${{weightIssue.code}}`);
  }}
  if (record.tags.length > 16) {{
    errors.push("tags:max-length");
  }}
  if (record.status === "archived" && record.weight > 1000) {{
    errors.push("status:archived-weight");
  }}
  return errors;
}}
"#
        )
    } else {
        format!(
            r#"import {{ requireNonEmpty, requirePositive }} from "@mono/shared-utils";
import type {{ {type_name}Record }} from "./model";

export function validate{type_name}Payload(entry: {type_name}Record): string[] {{
  const problems: string[] = [];
  const primaryIssue = requireNonEmpty("id", entry.id);
  if (primaryIssue) {{
    problems.push(`${{primaryIssue.field}}:${{primaryIssue.code}}`);
  }}
  const orgIssue = requireNonEmpty("tenantId", entry.tenantId);
  if (orgIssue) {{
    problems.push(`${{orgIssue.field}}:${{orgIssue.code}}`);
  }}
  const titleIssue = requireNonEmpty("label", entry.label);
  if (titleIssue) {{
    problems.push(`${{titleIssue.field}}:${{titleIssue.code}}`);
  }}
  const scoreIssue = requirePositive("weight", entry.weight);
  if (scoreIssue) {{
    problems.push(`${{scoreIssue.field}}:${{scoreIssue.code}}`);
  }}
  if (entry.tags.length > 16) {{
    problems.push("tags:limit-exceeded");
  }}
  if (entry.status === "archived" && entry.weight > 1000) {{
    problems.push("status:archived-limit");
  }}
  return problems;
}}
"#
        )
    };
    write_file(root, &format!("{dir}/src/validators.ts"), validator_source)?;

    // Shared audit/response envelope block across all domain packages.
    write_file(
        root,
        &format!("{dir}/src/handlers.ts"),
        format!(
            r#"import type {{ {type_name}Summary }} from "./model";

export interface {type_name}Response {{
  ok: boolean;
  domain: string;
  activeCount: number;
  totalWeight: number;
  checksum: number;
}}

export function build{type_name}Response(
  summary: {type_name}Summary,
  tenantHeader: string | null,
  traceHeader: string | null,
): {type_name}Response {{
  const tenant = (tenantHeader ?? "default").trim().toLowerCase();
  const trace = (traceHeader ?? "local").trim().toLowerCase();
  let checksum = tenant.length * 17 + trace.length * 31;
  checksum += summary.activeCount * 13;
  checksum += summary.totalWeight * 7;
  if (summary.activeCount === 0 && summary.totalWeight === 0) {{
    checksum = 1;
  }}
  return {{
    ok: summary.activeCount >= 0,
    domain: summary.domain,
    activeCount: summary.activeCount,
    totalWeight: summary.totalWeight,
    checksum,
  }};
}}
"#
        ),
    )?;
    write_file(
        root,
        &format!("{dir}/src/hooks.ts"),
        format!(
            r#"import type {{ {type_name}Record }} from "./model";

export function selectActive{type_name}Ids(records: readonly {type_name}Record[]): string[] {{
  return records.filter((item) => item.status === "active").map((item) => item.id);
}}

export function createMock{type_name}State(tenantId: string): {type_name}Record[] {{
  return [
    {{
      id: "{domain}-seed-{index}",
      tenantId,
      label: "{type_name} Seed",
      weight: 10 + {index},
      status: "active",
      tags: ["default", "{domain}"],
    }},
  ];
}}
"#
        ),
    )?;
    write_file(
        root,
        &format!("{dir}/src/service.test.ts"),
        format!(
            r#"import {{ describe, expect, it }} from "vitest";
import {{ create{type_name}Service }} from "./service";
import {{ build{type_name}Response }} from "./handlers";
import {{ createMock{type_name}State, selectActive{type_name}Ids }} from "./hooks";

describe("{type_name}Service", () => {{
  it("summarizes seeded records", () => {{
    const seed = createMock{type_name}State("acme");
    const service = create{type_name}Service(seed);
    const summary = service.summarize();
    const response = build{type_name}Response(summary, "acme", "trace-1");
    expect(selectActive{type_name}Ids(seed).length).toBe(1);
    expect(response.ok).toBe(true);
  }});
}});
"#
        ),
    )?;
    write_file(
        root,
        &format!("{dir}/dist/index.js"),
        format!("export const compiled{type_name} = true;\n"),
    )?;
    write_file(
        root,
        &format!("{dir}/dist/index.d.ts"),
        format!("export declare const compiled{type_name}: boolean;\n"),
    )
}
