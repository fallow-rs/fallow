import { describe, expect, it } from "vitest";
import { shellQuote } from "./shell-quote";

describe("shellQuote", () => {
  it.each([
    ["src/a.ts", "src/a.ts"],
    ["src/$(touch pwned).ts", "'src/$(touch pwned).ts'"],
    ["src/`id`.ts", "'src/`id`.ts'"],
    ["src/it's a.ts", "'src/it'\\''s a.ts'"],
    ["-dash.ts; id #", "'-dash.ts; id #'"],
    ["src/back\\slash.ts", "'src/back\\slash.ts'"],
  ])("quotes %j without a control character as a literal", (value, quoted) => {
    expect(shellQuote(value)).toBe(quoted);
  });

  it("escapes each control character, quote and backslash in the ANSI-C form", () => {
    expect(shellQuote("a\r\nb\t\x1b[2J\x7f")).toBe("$'a\\r\\nb\\t\\x1b[2J\\x7f'");
    expect(shellQuote("it's\\n\n$(id)")).toBe("$'it\\'s\\\\n\\n$(id)'");
  });
});
