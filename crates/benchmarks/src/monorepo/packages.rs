use std::io;
use std::path::Path;

use super::write_file;

pub(super) fn write_base_packages(root: &Path) -> io::Result<()> {
    write_config_and_token_packages(root)?;
    write_shared_utils_package(root)?;
    write_ui_package(root)?;
    write_api_client_package(root)
}

fn write_config_and_token_packages(root: &Path) -> io::Result<()> {
    write_tsconfig_and_eslint_packages(root)?;
    write_tokens_package(root)
}

fn write_tsconfig_and_eslint_packages(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "packages/tsconfig/package.json",
        r#"{
  "name": "@mono/tsconfig",
  "private": true,
  "exports": {
    "./base": "./tsconfig.base.json"
  }
}
"#,
    )?;
    write_file(
        root,
        "packages/tsconfig/tsconfig.base.json",
        r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "Bundler",
    "jsx": "react-jsx",
    "strict": true,
    "composite": true,
    "declaration": true
  }
}
"#,
    )?;
    write_file(
        root,
        "packages/tsconfig/tsconfig.json",
        r#"{
  "extends": "./tsconfig.base.json",
  "files": []
}
"#,
    )?;

    write_file(
        root,
        "packages/eslint-config/package.json",
        r#"{
  "name": "@mono/eslint-config",
  "private": true,
  "type": "module",
  "main": "src/index.ts",
  "exports": { ".": "./src/index.ts" },
  "dependencies": { "@eslint/js": "9.20.0" }
}
"#,
    )?;
    write_file(
        root,
        "packages/eslint-config/tsconfig.json",
        r#"{ "extends": "../tsconfig/tsconfig.base.json", "include": ["src"] }"#,
    )?;
    write_file(
        root,
        "packages/eslint-config/src/index.ts",
        r#"import js from "@eslint/js";

export const baseEslintConfig = [js.configs.recommended];
export const unusedLegacyRulePreset = { rules: { "no-console": "warn" } };
"#,
    )
}

fn write_tokens_package(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "packages/tokens/package.json",
        r#"{
  "name": "@mono/tokens",
  "private": true,
  "type": "module",
  "main": "src/index.ts",
  "exports": { ".": "./src/index.ts", "./theme.css": "./src/theme.css" }
}
"#,
    )?;
    write_file(
        root,
        "packages/tokens/tsconfig.json",
        r#"{ "extends": "../tsconfig/tsconfig.base.json", "include": ["src"] }"#,
    )?;
    write_file(
        root,
        "packages/tokens/src/index.ts",
        "export * from \"./colors\";\nexport * from \"./spacing\";\n",
    )?;
    write_file(
        root,
        "packages/tokens/src/colors.ts",
        r##"export const palette = {
  brand: "#0055cc",
  surface: "#ffffff",
  border: "#d9e1ec",
  danger: "#c62828",
} as const;

export type PaletteKey = keyof typeof palette;
export const unusedDeprecatedColor = "#ff00ff";
"##,
    )?;
    write_file(
        root,
        "packages/tokens/src/spacing.ts",
        r"export const spacing = {
  xs: 4,
  sm: 8,
  md: 16,
  lg: 24,
  xl: 32,
} as const;

export const remFromPx = (px: number): string => `${px / 16}rem`;
",
    )?;
    write_file(
        root,
        "packages/tokens/src/theme.css",
        r":root {
  --color-brand: #0055cc;
  --color-surface: #ffffff;
  --space-md: 16px;
}

.mono-surface {
  background: var(--color-surface);
  padding: var(--space-md);
}
",
    )
}

fn write_shared_utils_package(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "packages/shared-utils/package.json",
        r#"{
  "name": "@mono/shared-utils",
  "private": true,
  "type": "module",
  "main": "src/index.ts",
  "exports": { ".": "./src/index.ts" },
  "scripts": { "test": "vitest run" },
  "dependencies": { "clsx": "2.1.1", "date-fns": "4.1.0" },
  "devDependencies": { "vitest": "3.0.0", "typescript": "5.8.0" }
}
"#,
    )?;
    write_file(
        root,
        "packages/shared-utils/tsconfig.json",
        r#"{
  "extends": "../tsconfig/tsconfig.base.json",
  "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["./src/*"] } },
  "include": ["src"]
}
"#,
    )?;
    write_file(
        root,
        "packages/shared-utils/src/index.ts",
        r#"export { formatCurrency, joinClassNames } from "./format";
export type { FormatCurrencyOptions } from "./format";
export * from "./validate";
export * from "./collection";
export * from "./date";
"#,
    )?;
    write_file(
        root,
        "packages/shared-utils/src/format.ts",
        r#"import { clsx } from "clsx";

export interface FormatCurrencyOptions {
  currency: string;
  precision?: number;
}

export function formatCurrency(amountCents: number, options: FormatCurrencyOptions): string {
  const precision = options.precision ?? 2;
  const normalized = (amountCents / 100).toFixed(precision);
  return `${options.currency.toUpperCase()} ${normalized}`;
}

export function joinClassNames(...parts: Array<string | false | null | undefined>): string {
  return clsx(...parts);
}

export function formatDebugTrace(scope: string, payload: Record<string, unknown>): string {
  const keys = Object.keys(payload).sort();
  return `[${scope}] ${keys.map((key) => `${key}=${String(payload[key])}`).join(" ")}`;
}

export function unusedSlugify(value: string): string {
  return value.trim().toLowerCase().replaceAll(/\s+/g, "-");
}
"#,
    )?;
    write_file(
        root,
        "packages/shared-utils/src/validate.ts",
        r#"export interface ValidationIssue {
  field: string;
  code: string;
  message: string;
}

export function requireNonEmpty(field: string, value: string): ValidationIssue | null {
  if (value.trim().length === 0) {
    return { field, code: "required", message: `${field} must not be empty` };
  }
  return null;
}

export function requirePositive(field: string, value: number): ValidationIssue | null {
  if (!Number.isFinite(value) || value <= 0) {
    return { field, code: "positive", message: `${field} must be positive` };
  }
  return null;
}

export function normalizeIdentifier(raw: string): string {
  return raw.trim().toLowerCase().replaceAll(/[^a-z0-9_-]/g, "-");
}
"#,
    )?;
    write_file(
        root,
        "packages/shared-utils/src/collection.ts",
        r"export function indexBy<T, K extends string>(
  items: readonly T[],
  keyOf: (item: T) => K,
): Record<K, T> {
  const result = {} as Record<K, T>;
  for (const item of items) {
    result[keyOf(item)] = item;
  }
  return result;
}

export function chunkItems<T>(items: readonly T[], size: number): T[][] {
  const bounded = Math.max(1, size);
  const chunks: T[][] = [];
  for (let offset = 0; offset < items.length; offset += bounded) {
    chunks.push(items.slice(offset, offset + bounded));
  }
  return chunks;
}
",
    )?;
    write_file(
        root,
        "packages/shared-utils/src/date.ts",
        r#"import { format } from "date-fns";

export function formatIsoDate(date: Date): string {
  return format(date, "yyyy-MM-dd");
}

export function isExpired(timestampMs: number, nowMs: number): boolean {
  return timestampMs <= nowMs;
}
"#,
    )?;
    write_file(
        root,
        "packages/shared-utils/src/unused-legacy.ts",
        r#"export const LEGACY_VERSION = "0.9.0";

export function computeLegacyChecksum(input: string): number {
  let checksum = 0;
  for (let index = 0; index < input.length; index += 1) {
    checksum = (checksum * 31 + input.charCodeAt(index)) % 65_521;
  }
  return checksum;
}
"#,
    )?;
    write_file(
        root,
        "packages/shared-utils/src/format.test.ts",
        r#"import { describe, expect, it } from "vitest";
import { formatCurrency, formatDebugTrace } from "./format";

describe("format", () => {
  it("formats currency and debug traces", () => {
    expect(formatCurrency(1250, { currency: "usd" })).toBe("USD 12.50");
    expect(formatDebugTrace("orders", { count: 2 })).toContain("orders");
  });
});
"#,
    )?;
    write_file(
        root,
        "packages/shared-utils/dist/index.js",
        "export const compiledBundle = true;\n",
    )
}

fn write_ui_package(root: &Path) -> io::Result<()> {
    write_ui_manifests(root)?;
    write_ui_core_components(root)?;
    write_ui_data_grid_and_hooks(root)?;
    write_ui_stories_and_tests(root)
}

fn write_ui_manifests(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "packages/ui/package.json",
        r#"{
  "name": "@mono/ui",
  "private": true,
  "type": "module",
  "main": "src/index.ts",
  "exports": { ".": "./src/index.ts" },
  "scripts": { "test": "vitest run", "storybook": "storybook dev -p 6006" },
  "dependencies": {
    "@mono/shared-utils": "workspace:*",
    "@mono/tokens": "workspace:*",
    "react": "19.0.0"
  },
  "devDependencies": {
    "@storybook/react": "8.6.0",
    "tailwindcss": "4.0.0",
    "typescript": "5.8.0",
    "vitest": "3.0.0"
  }
}
"#,
    )?;
    write_file(
        root,
        "packages/ui/tsconfig.json",
        r#"{
  "extends": "../tsconfig/tsconfig.base.json",
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "@/*": ["./src/*"],
      "@mono/shared-utils": ["../shared-utils/src/index.ts"],
      "@mono/tokens": ["../tokens/src/index.ts"]
    }
  },
  "references": [{ "path": "../shared-utils" }, { "path": "../tokens" }],
  "include": ["src"]
}
"#,
    )?;
    write_file(
        root,
        "packages/ui/tailwind.config.ts",
        r##"export default {
  content: ["./src/**/*.{ts,tsx}"],
  theme: { extend: { colors: { brand: "#0055cc" } } },
};
"##,
    )?;
    write_file(
        root,
        "packages/ui/src/index.ts",
        r#"export { Button } from "./button";
export type { ButtonProps } from "./button";
export { Card } from "./card";
export { Modal } from "./modal";
export { DataGrid } from "./data-grid";
export { useDisclosure } from "./hooks/use-disclosure";
"#,
    )
}

fn write_ui_core_components(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "packages/ui/src/button.tsx",
        r#"import { joinClassNames } from "@mono/shared-utils";
import { palette } from "@mono/tokens";

export interface ButtonProps {
  label: string;
  tone?: "primary" | "danger";
  disabled?: boolean;
  onClick?: () => void;
}

export function Button({ label, tone = "primary", disabled = false, onClick }: ButtonProps) {
  const color = tone === "danger" ? palette.danger : palette.brand;
  const className = joinClassNames("mono-btn", tone === "danger" && "mono-btn-danger");
  return (
    <button className={className} style={{ backgroundColor: color }} disabled={disabled} onClick={onClick}>
      {label}
    </button>
  );
}

export const UnusedLegacyButton = () => <button>legacy</button>;
"#,
    )?;
    write_file(
        root,
        "packages/ui/src/card.tsx",
        r#"import type { ReactNode } from "react";
import { palette, spacing } from "@mono/tokens";

export interface CardProps {
  title: string;
  children: ReactNode;
}

export function Card({ title, children }: CardProps) {
  return (
    <section style={{ borderColor: palette.border, padding: spacing.md }}>
      <h2>{title}</h2>
      <div>{children}</div>
    </section>
  );
}

export const CardStoryFixture = {
  title: "Quarterly Revenue",
  summary: "Storybook preview card",
};
"#,
    )?;
    write_file(
        root,
        "packages/ui/src/modal.tsx",
        r#"import type { ReactNode } from "react";
import { useDisclosure } from "./hooks/use-disclosure";

export interface ModalProps {
  title: string;
  children: ReactNode;
}

export function Modal({ title, children }: ModalProps) {
  const { open, toggle } = useDisclosure(false);
  return (
    <div data-open={open}>
      <button onClick={toggle}>{title}</button>
      {open ? <dialog open>{children}</dialog> : null}
    </div>
  );
}
"#,
    )
}

fn write_ui_data_grid_and_hooks(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "packages/ui/src/data-grid.tsx",
        r#"import { chunkItems } from "@mono/shared-utils";

export interface GridColumn<T> {
  key: string;
  header: string;
  render: (row: T) => string;
}

export function DataGrid<T>({
  rows,
  columns,
  pageSize = 25,
}: {
  rows: readonly T[];
  columns: readonly GridColumn<T>[];
  pageSize?: number;
}) {
  const pages = chunkItems(rows, pageSize);
  const firstPage = pages[0] ?? [];
  return (
    <table>
      <thead>
        <tr>
          {columns.map((column) => (
            <th key={column.key}>{column.header}</th>
          ))}
        </tr>
      </thead>
      <tbody>
        {firstPage.map((row, rowIndex) => (
          <tr key={rowIndex}>
            {columns.map((column) => (
              <td key={column.key}>{column.render(row)}</td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );
}
"#,
    )?;
    write_file(
        root,
        "packages/ui/src/hooks/use-disclosure.ts",
        r"export interface DisclosureState {
  open: boolean;
  toggle: () => void;
}

export function useDisclosure(initialOpen: boolean): DisclosureState {
  let open = initialOpen;
  return {
    get open() {
      return open;
    },
    toggle() {
      open = !open;
    },
  };
}
",
    )
}

fn write_ui_stories_and_tests(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "packages/ui/src/button.stories.tsx",
        r#"import { Button } from "./button";
import { Card, CardStoryFixture } from "./card";

export default { title: "UI/Button", component: Button };

export const Primary = () => (
  <Card title={CardStoryFixture.title}>
    <Button label="Save changes" />
  </Card>
);
"#,
    )?;
    write_file(
        root,
        "packages/ui/src/button.test.tsx",
        r#"import { describe, expect, it } from "vitest";
import { Button } from "./button";

describe("Button", () => {
  it("creates an element", () => {
    expect(Button({ label: "Submit" })).toBeDefined();
  });
});
"#,
    )?;
    write_file(
        root,
        "packages/ui/dist/index.js",
        "export const uiDist = true;\n",
    )?;
    write_file(
        root,
        "packages/ui/dist/index.d.ts",
        "export declare const uiDist: boolean;\n",
    )
}

fn write_api_client_package(root: &Path) -> io::Result<()> {
    write_api_client_manifests(root)?;
    write_api_client_modules(root)
}

fn write_api_client_manifests(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "packages/api-client/package.json",
        r#"{
  "name": "@mono/api-client",
  "private": true,
  "type": "module",
  "main": "src/index.ts",
  "exports": { ".": "./src/index.ts" },
  "scripts": { "test": "vitest run" },
  "dependencies": { "@mono/shared-utils": "workspace:*" },
  "devDependencies": { "vitest": "3.0.0", "typescript": "5.8.0" }
}
"#,
    )?;
    write_file(
        root,
        "packages/api-client/tsconfig.json",
        r#"{
  "extends": "../tsconfig/tsconfig.base.json",
  "compilerOptions": {
    "baseUrl": ".",
    "paths": { "@mono/shared-utils": ["../shared-utils/src/index.ts"] }
  },
  "references": [{ "path": "../shared-utils" }],
  "include": ["src"]
}
"#,
    )?;
    write_file(
        root,
        "packages/api-client/src/index.ts",
        r#"export * from "./client";
export * from "./orders";
export * from "./invoices";
export * from "./retry";
"#,
    )?;
    write_file(
        root,
        "packages/api-client/src/client.ts",
        r#"import { normalizeIdentifier } from "@mono/shared-utils";

export interface ApiRequestOptions {
  tenantId: string;
  traceId: string;
  token: string;
}

export class MonorepoApiClient {
  constructor(private readonly baseUrl: string) {}

  buildHeaders(options: ApiRequestOptions): Record<string, string> {
    const tenant = normalizeIdentifier(options.tenantId);
    const trace = normalizeIdentifier(options.traceId);
    return {
      authorization: `Bearer ${options.token}`,
      "x-tenant": tenant,
      "x-trace": trace,
      "x-origin": this.baseUrl,
    };
  }
}

export const unusedClientDebugFlag = false;
"#,
    )
}

fn write_api_client_modules(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "packages/api-client/src/orders.ts",
        r#"import { formatCurrency } from "@mono/shared-utils";
import type { ApiRequestOptions } from "./client";
import { MonorepoApiClient } from "./client";

export interface OrderSummary {
  id: string;
  customer: string;
  amountCents: number;
  currency: string;
}

export function fetchOrderSummaries(
  client: MonorepoApiClient,
  options: ApiRequestOptions,
): Array<OrderSummary & { displayAmount: string }> {
  const headers = client.buildHeaders(options);
  const seed: OrderSummary[] = [
    { id: `${headers["x-tenant"]}-1`, customer: "Acme", amountCents: 4900, currency: "USD" },
    { id: `${headers["x-tenant"]}-2`, customer: "Northwind", amountCents: 12900, currency: "USD" },
  ];
  return seed.map((order) => ({
    ...order,
    displayAmount: formatCurrency(order.amountCents, { currency: order.currency }),
  }));
}
"#,
    )?;
    write_file(
        root,
        "packages/api-client/src/invoices.ts",
        r#"import { formatIsoDate } from "@mono/shared-utils";
import type { ApiRequestOptions } from "./client";
import { MonorepoApiClient } from "./client";

export interface InvoiceRecord {
  id: string;
  issuedOn: string;
  totalCents: number;
}

export function fetchInvoices(
  client: MonorepoApiClient,
  options: ApiRequestOptions,
): InvoiceRecord[] {
  const headers = client.buildHeaders(options);
  return [
    {
      id: `${headers["x-tenant"]}-inv-1`,
      issuedOn: formatIsoDate(new Date(1_700_000_000_000)),
      totalCents: 18_500,
    },
  ];
}
"#,
    )?;
    write_file(
        root,
        "packages/api-client/src/retry.ts",
        r"export interface RetryPolicy {
  maxAttempts: number;
  baseDelayMs: number;
  maxDelayMs: number;
}

export function computeBackoffMs(attempt: number, policy: RetryPolicy): number {
  const clampedAttempt = Math.max(0, Math.min(attempt, policy.maxAttempts));
  const delay = policy.baseDelayMs * 2 ** clampedAttempt;
  return Math.min(delay, policy.maxDelayMs);
}
",
    )?;
    write_file(
        root,
        "packages/api-client/src/client.test.ts",
        r#"import { describe, expect, it } from "vitest";
import { MonorepoApiClient } from "./client";

describe("MonorepoApiClient", () => {
  it("normalizes headers", () => {
    const client = new MonorepoApiClient("https://api.example.test");
    const headers = client.buildHeaders({ tenantId: "Acme", traceId: "Trace-1", token: "tok" });
    expect(headers["x-tenant"]).toBe("acme");
  });
});
"#,
    )
}
