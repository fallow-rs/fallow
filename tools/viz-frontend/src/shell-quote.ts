const SAFE_UNQUOTED = /^[\w@%+=:,./-]+$/;

const isControlCode = (code: number): boolean => code < 0x20 || code === 0x7f;

const hasControlChar = (value: string): boolean => {
  for (let i = 0; i < value.length; i++) {
    if (isControlCode(value.charCodeAt(i))) return true;
  }
  return false;
};

const ANSI_C_ESCAPES: ReadonlyMap<string, string> = new Map([
  ["\\", "\\\\"],
  ["'", "\\'"],
  ["\n", "\\n"],
  ["\r", "\\r"],
  ["\t", "\\t"],
]);

const ansiCEscape = (char: string): string => {
  const escape = ANSI_C_ESCAPES.get(char);
  if (escape !== undefined) return escape;
  const code = char.charCodeAt(0);
  return isControlCode(code) ? `\\x${code.toString(16).padStart(2, "0")}` : char;
};

/**
 * Quote one shell argument for a POSIX shell. A path with a space or a shell
 * character stays one argument; a plain path stays unquoted. The commands join
 * each value to its flag with `=`, so a value that starts with `-` is not read
 * as another flag.
 *
 * A value with an ASCII control character gets the ANSI-C form `$'...'`. The
 * copied command then has no raw line break, which a terminal reads as Enter,
 * and no raw escape character.
 */
export const shellQuote = (value: string): string => {
  if (SAFE_UNQUOTED.test(value)) return value;
  if (!hasControlChar(value)) return `'${value.replaceAll("'", `'\\''`)}'`;
  return `$'${Array.from(value, ansiCEscape).join("")}'`;
};
