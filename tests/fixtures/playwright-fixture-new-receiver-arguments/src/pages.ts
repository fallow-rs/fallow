export class Page {
  constructor(public readonly label: string) {}

  go(): number {
    return 1;
  }
}

export class Pages {
  Page = Page;

  label(): string {
    return "home";
  }

  idle(): number {
    return 2;
  }
}
