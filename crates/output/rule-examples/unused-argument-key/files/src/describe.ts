interface Input {
  name: string;
  source: string;
}

export const describe = (input: Input) => input.name;
