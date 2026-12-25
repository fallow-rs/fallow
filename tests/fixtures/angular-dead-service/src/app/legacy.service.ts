import { Injectable } from "@angular/core";
import { formatLegacy } from "./legacy-format";

@Injectable({ providedIn: "root" })
export class LegacyService {
  label() {
    return formatLegacy();
  }
}
