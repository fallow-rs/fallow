import { createHash } from "node:crypto";

/** The byte span and the content hash of a declaration that a source edit removes. */
export const declarationEditGuard = (declaration) => {
  const sourceFile = declaration.getSourceFile();
  const start = declaration.getStart(sourceFile);
  const end = declaration.end;
  const text = sourceFile.text.slice(start, end);
  return {
    start: Buffer.byteLength(sourceFile.text.slice(0, start), "utf8"),
    end: Buffer.byteLength(sourceFile.text.slice(0, end), "utf8"),
    declaration_sha256: createHash("sha256").update(text).digest("hex"),
  };
};
