// Negative (#5399): a function-scope `const` that holds a path built only from
// trusted bases and literal segments cannot carry caller input.
import * as fs from "node:fs";
import * as path from "node:path";

export function renderCertificate(): Buffer {
  const logoPath = path.join(process.cwd(), "public/static/logo.png");
  return fs.readFileSync(logoPath);
}

export const readFixture = (): string => {
  const name = "fixture.json";
  const fixturePath = path.join(__dirname, name);
  return fs.readFileSync(fixturePath, "utf8");
};

// This module reads request input, so its `path.join` / `path.resolve` calls
// pass the same-module source gate.
export const requestUrl = (req: { url: string }): string => req.url;
