import type {
  GenericHolder,
  OpenService,
  OverrideService,
  PlainService,
  PrivateService,
  ReadonlyService,
} from "./services";
import { OverriddenBase } from "./repos";

// `this.store` also credits the base member that `override store` overrides.
// Without that member, this class does not compile.
class LocalStore extends OverriddenBase {
  constructor(override store: string) {
    super();
  }

  run() {
    return this.store;
  }
}

export function main(
  readonlyService: ReadonlyService,
  overrideService: OverrideService,
  openService: OpenService,
  holder: GenericHolder,
  plain: PlainService,
  hidden: PrivateService,
) {
  readonlyService.run();
  overrideService.run();
  openService.repo.viaInstance();
  holder.run();
  plain.repo.viaPlain();
  hidden.repo.viaPrivate();
  new LocalStore("local").run();
}
