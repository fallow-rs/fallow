export default function readDefault(): string | undefined {
  return process.env.DEFAULT_SECRET;
}

export const unrelated = 1;
