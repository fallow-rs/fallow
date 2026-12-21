// The Unused lens parts of the file panel.
import type { VizFile } from "./types";
import { el } from "./dom";
import { commandHint, sectionEl } from "./panel-parts";

/** Dead-code evidence: the unused file itself, or its unused exports. */
export const deadCodeSection = (file: VizFile): HTMLElement | null => {
  if (file.status === "unused") {
    // The "why" now rides the "Unused file" status label on hover; this section
    // is just the verify command.
    const dead = sectionEl("Dead code");
    dead.appendChild(commandHint("Verify", `fallow dead-code --trace ${file.path}`));
    return dead;
  }
  if (file.unused_exports && file.unused_exports.length > 0) {
    const dead = sectionEl("Unused exports");
    const tags = el("div", "tag-list");
    for (const name of file.unused_exports.slice(0, 20)) {
      tags.appendChild(el("span", "tag", name));
    }
    if (file.unused_exports.length > 20) {
      tags.appendChild(el("span", "muted", `… ${file.unused_exports.length - 20} more`));
    }
    dead.appendChild(tags);
    dead.appendChild(commandHint("Verify", `fallow trace ${file.path}#${file.unused_exports[0]}`));
    return dead;
  }
  return null;
};
