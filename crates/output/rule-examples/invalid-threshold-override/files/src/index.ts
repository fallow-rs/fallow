const fallback = "unknown";

// fallow-override-threshold-next-line maxCognitive=40
export function parse(input: string) {
  return input.trim() || fallback;
}
