import type {
  AliasService,
  DefaultService,
  GenericHolder,
  HiddenService,
  OpenService,
  OverrideService,
  PlainService,
  PrivateService,
  ReadonlyService,
  UnboundedService,
} from "./services";
import { OverriddenBase } from "./repos";
import { imported } from "./services";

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
  defaulted: DefaultService,
  unbounded: UnboundedService,
  aliased: AliasService,
  shadowed: HiddenService,
) {
  readonlyService.run();
  overrideService.run();
  openService.repo.viaInstance();
  holder.run();
  defaulted.run();
  unbounded.run();
  aliased.run();
  shadowed.run();
  new imported();
  plain.repo.viaPlain();
  hidden.repo.viaPrivate();
  new LocalStore("local").run();
}
