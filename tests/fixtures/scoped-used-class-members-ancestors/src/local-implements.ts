interface Lifecycle {
  boot(): void;
}

abstract class LocalHooked implements Lifecycle {
  abstract boot(): void;
}

export class Hooked extends LocalHooked {
  boot(): void {}
}
