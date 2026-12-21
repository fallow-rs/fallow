// Small DOM builders that the panel and its Health section share.
import type {
  AnalysisAvailabilityView,
  AnalysisId,
  FindingActionView,
  GenericFindingView,
} from "./data";
import { copyButton, el } from "./dom";

export const sectionEl = (title: string, hint?: string): HTMLElement => {
  const section = el("section");
  const heading = el("h3", undefined, title);
  // Optional "why" hangs off the header on hover instead of an always-on line
  // below the section, matching the status-label tooltips.
  if (hint) heading.dataset.tip = hint;
  section.appendChild(heading);
  return section;
};

/**
 * One row of the facts list. The optional third slot is the term's
 * definition: it hangs off a hover tooltip instead of a glossary line,
 * so the panel shows numbers and explains itself only when asked.
 */
export type KvPair = [key: string, value: string | HTMLElement, hint?: string];

export const kvEl = (pairs: KvPair[]): HTMLElement => {
  const dl = el("dl", "kv");
  for (const [key, value, hint] of pairs) {
    const dt = el("dt", undefined, key);
    if (hint) {
      dt.classList.add("hinted");
      dt.dataset.tip = hint;
    }
    const dd = el("dd");
    if (typeof value === "string") dd.textContent = value;
    else dd.appendChild(value);
    dl.append(dt, dd);
  }
  return dl;
};

export const sev = (cls: string, text: string): HTMLElement => el("span", cls, text);

export const SIGNAL_LABELS: Record<AnalysisId | "overview", string> = {
  overview: "Overview",
  unused: "Unused",
  duplication: "Duplication",
  architecture: "Architecture",
  health: "Health",
  security: "Security",
  dependencies: "Dependencies",
  frameworks: "Frameworks",
  styling: "Styling",
  flags: "Feature flags",
};

export const availabilityMessage = (
  id: AnalysisId,
  availability: AnalysisAvailabilityView,
): HTMLElement => {
  if (availability.state === "complete") {
    return el("div", "sev-ok", `No ${availability.unit} for this file`);
  }
  const labels: Record<Exclude<AnalysisAvailabilityView["state"], "complete">, string> = {
    disabled: "Disabled",
    notApplicable: "Not applicable",
    unavailable: "Unavailable",
  };
  const message = el("div", "availability-state");
  message.appendChild(sev("sev-info", labels[availability.state]));
  message.appendChild(
    document.createTextNode(
      availability.reason ? `: ${availability.reason}` : ` for ${SIGNAL_LABELS[id]}`,
    ),
  );
  return message;
};

export const findingActions = (actions: FindingActionView[]): HTMLElement | null => {
  if (actions.length === 0) return null;
  const wrap = el("div", "finding-actions");
  for (const action of actions) {
    if (action.command) wrap.appendChild(commandHint(action.label, action.command));
    else if (action.description) {
      wrap.appendChild(el("div", "muted", `${action.label}: ${action.description}`));
    }
  }
  if (wrap.childNodes.length === 0) return null;
  return wrap;
};

export const genericFindingEl = (finding: GenericFindingView): HTMLElement => {
  const article = el("article", "analysis-finding");
  const heading = el("h4", undefined, finding.title);
  if (finding.severity) {
    heading.appendChild(
      sev(
        ["critical", "high", "error"].includes(finding.severity.toLowerCase())
          ? "sev-error"
          : "sev-warn",
        ` ${finding.severity}`,
      ),
    );
  }
  article.appendChild(heading);
  if (finding.path) {
    article.appendChild(
      el("div", "muted", `${finding.path}${finding.line === null ? "" : `:${finding.line}`}`),
    );
  }
  if (finding.detail) article.appendChild(el("p", "finding-evidence", finding.detail));
  if (finding.metrics.length > 0) article.appendChild(kvEl(finding.metrics));
  const actions = findingActions(finding.actions);
  if (actions) article.appendChild(actions);
  return article;
};

/** A neat, copyable command row: a label, the command (ellipsized to fit),
 *  and a copy button. Replaces the bare "verify: <code>" action hints. */
export const commandHint = (label: string, command: string): HTMLElement => {
  const row = el("div", "cmd-hint");
  row.appendChild(el("span", "cmd-label", label));
  const code = document.createElement("code");
  code.textContent = command;
  code.title = command;
  row.appendChild(code);
  row.appendChild(copyButton("cmd-copy", "Copy", () => command));
  return row;
};
