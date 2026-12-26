use std::io;
use std::path::Path;

use super::write_file;

pub(super) fn write_apps(root: &Path) -> io::Result<()> {
    write_web_app(root)?;
    write_admin_app(root)?;
    write_docs_app(root)
}

fn write_web_app(root: &Path) -> io::Result<()> {
    write_web_app_configs(root)?;
    write_web_app_routes(root)?;
    write_web_app_sources(root)
}

fn write_web_app_configs(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "apps/web/package.json",
        r#"{
  "name": "@mono/web",
  "private": true,
  "type": "module",
  "scripts": {
    "dev": "next dev",
    "build": "next build",
    "lint": "eslint .",
    "test": "vitest run"
  },
  "dependencies": {
    "@mono/analytics": "workspace:*",
    "@mono/api-client": "workspace:*",
    "@mono/auth": "workspace:*",
    "@mono/billing": "workspace:*",
    "@mono/feature-flags": "workspace:*",
    "@mono/forms": "workspace:*",
    "@mono/notifications": "workspace:*",
    "@mono/search": "workspace:*",
    "@mono/shared-utils": "workspace:*",
    "@mono/tokens": "workspace:*",
    "@mono/ui": "workspace:*",
    "next": "15.0.0",
    "react": "19.0.0",
    "react-dom": "19.0.0"
  },
  "devDependencies": {
    "@mono/eslint-config": "workspace:*",
    "eslint": "9.20.0",
    "tailwindcss": "4.0.0",
    "typescript": "5.8.0",
    "vitest": "3.0.0"
  }
}
"#,
    )?;
    write_file(
        root,
        "apps/web/tsconfig.json",
        r#"{
  "extends": "../../packages/tsconfig/tsconfig.base.json",
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "@/*": ["./src/*"],
      "@mono/ui": ["../../packages/ui/src/index.ts"],
      "@mono/shared-utils": ["../../packages/shared-utils/src/index.ts"],
      "@mono/api-client": ["../../packages/api-client/src/index.ts"]
    }
  },
  "references": [
    { "path": "../../packages/ui" },
    { "path": "../../packages/shared-utils" },
    { "path": "../../packages/api-client" }
  ],
  "include": ["app", "src"]
}
"#,
    )?;
    write_file(
        root,
        "apps/web/next.config.ts",
        r#"import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  transpilePackages: ["@mono/ui", "@mono/shared-utils", "@mono/api-client"],
};

export default nextConfig;
"#,
    )?;
    write_file(
        root,
        "apps/web/tailwind.config.ts",
        r##"export default {
  content: ["./app/**/*.{ts,tsx}", "./src/**/*.{ts,tsx}", "../../packages/ui/src/**/*.{ts,tsx}"],
  theme: { extend: { colors: { brand: "#0055cc" } } },
};
"##,
    )?;
    write_file(
        root,
        "apps/web/eslint.config.mjs",
        "import { baseEslintConfig } from '@mono/eslint-config';\n\nexport default [...baseEslintConfig];\n",
    )?;
    write_file(
        root,
        "apps/web/vitest.config.ts",
        "import { defineConfig } from 'vitest/config';\n\nexport default defineConfig({ test: { include: ['src/**/*.test.{ts,tsx}'] } });\n",
    )
}

fn write_web_app_routes(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "apps/web/app/layout.tsx",
        r#"import type { ReactNode } from "react";
import "../src/styles/globals.css";

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="en">
      <body className="mono-surface">{children}</body>
    </html>
  );
}
"#,
    )?;
    write_file(
        root,
        "apps/web/app/page.tsx",
        r#"import { Button, Card } from "@mono/ui";
import { MonorepoApiClient, fetchOrderSummaries } from "@mono/api-client";
import { OrderTable } from "@/components/order-table";
import { createWebSessionContext } from "@/lib/session";

export default function HomePage() {
  const session = createWebSessionContext("acme", "home-1");
  const client = new MonorepoApiClient("https://api.example.test");
  const orders = fetchOrderSummaries(client, session);
  return (
    <main>
      <Card title="Recent Orders">
        <OrderTable orders={orders} />
        <Button label="Refresh" />
      </Card>
    </main>
  );
}
"#,
    )?;
    write_file(
        root,
        "apps/web/app/dashboard/page.tsx",
        r#"import { Card, Modal } from "@mono/ui";
import { createAuthService, buildAuthResponse, selectActiveAuthIds } from "@mono/auth";
import { createAnalyticsService, buildAnalyticsResponse } from "@mono/analytics";
import { createBillingService, buildBillingResponse } from "@mono/billing";
import { createNotificationsService, buildNotificationsResponse } from "@mono/notifications";
import { createSearchService, buildSearchResponse } from "@mono/search";
import { createFormsService, buildFormsResponse } from "@mono/forms";
import { createFeatureFlagsService, buildFeatureFlagsResponse } from "@mono/feature-flags";
import { formatDashboardSummary } from "@/lib/formatters";

export default function DashboardPage() {
  const authRecords = [{ id: "a-1", tenantId: "acme", label: "SSO", weight: 5, status: "active" as const, tags: ["sso"] }];
  const auth = buildAuthResponse(createAuthService(authRecords).summarize(), "acme", "dash");
  const analytics = buildAnalyticsResponse(createAnalyticsService([]).summarize(), "acme", "dash");
  const billing = buildBillingResponse(createBillingService([]).summarize(), "acme", "dash");
  const notifications = buildNotificationsResponse(createNotificationsService([]).summarize(), "acme", "dash");
  const search = buildSearchResponse(createSearchService([]).summarize(), "acme", "dash");
  const forms = buildFormsResponse(createFormsService([]).summarize(), "acme", "dash");
  const flags = buildFeatureFlagsResponse(createFeatureFlagsService([]).summarize(), "acme", "dash");
  const activeAuth = selectActiveAuthIds(authRecords).length;
  const label = formatDashboardSummary(
    auth.checksum + analytics.checksum + billing.checksum + notifications.checksum + search.checksum + forms.checksum + flags.checksum,
    activeAuth,
  );
  return (
    <Card title={label}>
      <Modal title="Inspect">
        <p>{label}</p>
      </Modal>
    </Card>
  );
}
"#,
    )?;
    write_file(
        root,
        "apps/web/app/api/orders/route.ts",
        r#"import { MonorepoApiClient, fetchOrderSummaries } from "@mono/api-client";
import { createWebSessionContext } from "@/lib/session";

export function GET(request: Request) {
  const tenant = request.headers.get("x-tenant") ?? "acme";
  const trace = request.headers.get("x-trace") ?? "orders-api";
  const client = new MonorepoApiClient("https://api.example.test");
  const orders = fetchOrderSummaries(client, createWebSessionContext(tenant, trace));
  return Response.json({ orders });
}
"#,
    )?;
    write_file(
        root,
        "apps/web/app/api/invoices/route.ts",
        r#"import { MonorepoApiClient, fetchInvoices } from "@mono/api-client";
import { createWebSessionContext } from "@/lib/session";

export function GET(request: Request) {
  const tenant = request.headers.get("x-tenant") ?? "acme";
  const trace = request.headers.get("x-trace") ?? "invoices-api";
  const client = new MonorepoApiClient("https://api.example.test");
  const invoices = fetchInvoices(client, createWebSessionContext(tenant, trace));
  return Response.json({ invoices });
}
"#,
    )
}

fn write_web_app_sources(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "apps/web/src/lib/session.ts",
        r#"import type { ApiRequestOptions } from "@mono/api-client";

export function createWebSessionContext(tenantId: string, traceId: string): ApiRequestOptions {
  return {
    tenantId,
    traceId,
    token: "web-session-token",
  };
}

export function unusedWebSessionHelper(): string {
  return "unused";
}
"#,
    )?;
    write_file(
        root,
        "apps/web/src/lib/formatters.ts",
        r#"import { formatCurrency } from "@mono/shared-utils";

export function formatDashboardSummary(checksum: number, activeAuth: number): string {
  return `Dashboard (${activeAuth} auth, ${formatCurrency(checksum, { currency: "usd" })})`;
}
"#,
    )?;
    write_file(
        root,
        "apps/web/src/lib/legacy-migration.ts",
        r"export function runLegacyMigration(): boolean {
  return false;
}
",
    )?;
    write_file(
        root,
        "apps/web/src/components/order-table.tsx",
        r#"import { DataGrid } from "@mono/ui";
import type { OrderSummary } from "@mono/api-client";

export function OrderTable({
  orders,
}: {
  orders: readonly (OrderSummary & { displayAmount: string })[];
}) {
  return (
    <DataGrid
      rows={orders}
      columns={[
        { key: "id", header: "ID", render: (row) => row.id },
        { key: "customer", header: "Customer", render: (row) => row.customer },
        { key: "amount", header: "Amount", render: (row) => row.displayAmount },
      ]}
    />
  );
}
"#,
    )?;
    write_file(
        root,
        "apps/web/src/components/order-table.test.tsx",
        r#"import { describe, expect, it } from "vitest";
import { OrderTable } from "./order-table";

describe("OrderTable", () => {
  it("renders rows", () => {
    expect(OrderTable({ orders: [] })).toBeDefined();
  });
});
"#,
    )?;
    write_file(
        root,
        "apps/web/src/styles/globals.css",
        r#"@import "@mono/tokens/theme.css";

.mono-btn {
  border: 0;
  color: #ffffff;
  padding: 0.5rem 1rem;
}

.mono-btn-danger {
  font-weight: 600;
}
"#,
    )?;
    write_file(
        root,
        "apps/web/.next/server/app/page.js",
        "export const builtNextPage = true;\n",
    )
}

fn write_admin_app(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "apps/admin/package.json",
        r#"{
  "name": "@mono/admin",
  "private": true,
  "type": "module",
  "scripts": {
    "dev": "vite",
    "build": "vite build",
    "test": "vitest run"
  },
  "dependencies": {
    "@mono/api-client": "workspace:*",
    "@mono/billing": "workspace:*",
    "@mono/shared-utils": "workspace:*",
    "@mono/ui": "workspace:*",
    "react": "19.0.0",
    "react-dom": "19.0.0"
  },
  "devDependencies": {
    "@vitejs/plugin-react": "4.3.0",
    "typescript": "5.8.0",
    "vite": "6.0.0",
    "vitest": "3.0.0"
  }
}
"#,
    )?;
    write_file(
        root,
        "apps/admin/tsconfig.json",
        r#"{
  "extends": "../../packages/tsconfig/tsconfig.base.json",
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "@/*": ["./src/*"],
      "@mono/ui": ["../../packages/ui/src/index.ts"]
    }
  },
  "references": [{ "path": "../../packages/ui" }, { "path": "../../packages/billing" }],
  "include": ["src"]
}
"#,
    )?;
    write_file(
        root,
        "apps/admin/vite.config.ts",
        r#"import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
});
"#,
    )?;
    write_file(
        root,
        "apps/admin/index.html",
        r#"<!doctype html>
<html>
  <body>
    <div id="root"></div>
    <script type="module" src="/src/main.tsx"></script>
  </body>
</html>
"#,
    )?;
    write_file(
        root,
        "apps/admin/src/main.tsx",
        r#"import { createRoot } from "react-dom/client";
import { AdminApp } from "./app";

const container = document.getElementById("root");
if (container) {
  createRoot(container).render(<AdminApp />);
}
"#,
    )?;
    write_file(
        root,
        "apps/admin/src/app.tsx",
        r#"import { TenantsPage } from "./pages/tenants";
import { BillingPage } from "./pages/billing";

export function AdminApp() {
  return (
    <main>
      <TenantsPage />
      <BillingPage />
    </main>
  );
}
"#,
    )?;
    write_file(
        root,
        "apps/admin/src/pages/tenants.tsx",
        r#"import { Button, Card } from "@mono/ui";
import { useAuditLog } from "../hooks/use-audit-log";

export function TenantsPage() {
  const entries = useAuditLog("tenants");
  return (
    <Card title={`Tenants (${entries.length})`}>
      <Button label="Export tenants" />
    </Card>
  );
}
"#,
    )?;
    write_file(
        root,
        "apps/admin/src/pages/billing.tsx",
        r#"import { Card } from "@mono/ui";
import { MonorepoApiClient, fetchInvoices } from "@mono/api-client";
import { createBillingService } from "@mono/billing";

export function BillingPage() {
  const client = new MonorepoApiClient("https://api.example.test");
  const invoices = fetchInvoices(client, { tenantId: "acme", traceId: "admin", token: "tok" });
  const summary = createBillingService([]).summarize();
  return (
    <Card title={`Billing (${invoices.length} invoices, ${summary.activeCount} active)`}>
      <p>{summary.domain}</p>
    </Card>
  );
}
"#,
    )?;
    write_file(
        root,
        "apps/admin/src/hooks/use-audit-log.ts",
        r#"import { isExpired } from "@mono/shared-utils";

export function useAuditLog(scope: string): string[] {
  const active = !isExpired(2_000_000_000_000, 1_700_000_000_000);
  return active ? [`${scope}:ready`] : [];
}
"#,
    )?;
    write_file(
        root,
        "apps/admin/src/pages/tenants.test.tsx",
        r#"import { describe, expect, it } from "vitest";
import { TenantsPage } from "./tenants";

describe("TenantsPage", () => {
  it("renders tenant card", () => {
    expect(TenantsPage()).toBeDefined();
  });
});
"#,
    )?;
    write_file(
        root,
        "apps/admin/dist/assets/index.js",
        "export const builtAdminAsset = true;\n",
    )
}

fn write_docs_app(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "apps/docs/package.json",
        r#"{
  "name": "@mono/docs",
  "private": true,
  "type": "module",
  "scripts": {
    "storybook": "storybook dev -p 6007",
    "build-storybook": "storybook build"
  },
  "dependencies": {
    "@mono/ui": "workspace:*",
    "react": "19.0.0"
  },
  "devDependencies": {
    "@storybook/react": "8.6.0",
    "typescript": "5.8.0"
  }
}
"#,
    )?;
    write_file(
        root,
        "apps/docs/tsconfig.json",
        r#"{
  "extends": "../../packages/tsconfig/tsconfig.base.json",
  "references": [{ "path": "../../packages/ui" }],
  "include": ["src", ".storybook"]
}
"#,
    )?;
    write_file(
        root,
        "apps/docs/.storybook/main.ts",
        r#"export default {
  stories: ["../src/stories/**/*.stories.tsx"],
  framework: "@storybook/react",
};
"#,
    )?;
    write_file(
        root,
        "apps/docs/src/stories/card.stories.tsx",
        r#"import { Card } from "@mono/ui";

export default { title: "Docs/Card", component: Card };

export const Overview = () => (
  <Card title="Quarterly Revenue">
    <p>Storybook preview card</p>
  </Card>
);
"#,
    )?;
    write_file(
        root,
        "apps/docs/src/stories/button.stories.tsx",
        r#"import { Button } from "@mono/ui";

export default { title: "Docs/Button", component: Button };

export const Danger = () => <Button label="Delete" tone="danger" />;
"#,
    )
}
