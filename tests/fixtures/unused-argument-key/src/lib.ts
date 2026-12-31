interface Input {
  name: string;
  source: string; // never read
}

export function describe(input: Input): string {
  return input.name;
}

export const total = ({ net }: { net: number; currency?: string } = { net: 0 }) => net * 1.21;
