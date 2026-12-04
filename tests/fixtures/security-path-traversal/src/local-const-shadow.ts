// Positive (#5399): an inner binding of the same name hides the trusted
// function-scope `const`, so the read of the inner binding must fire.
import * as fs from "node:fs";
import * as path from "node:path";

export function readShadowed(req: { query: { file: string } }): Buffer {
  const target = path.join(process.cwd(), "public/logo.png");
  {
    const target = path.join(process.cwd(), req.query.file);
    return fs.readFileSync(target);
  }
}
