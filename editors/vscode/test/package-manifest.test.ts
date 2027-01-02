import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

interface CommandContribution {
  readonly command: string;
  readonly title: string;
  readonly icon?: string;
}

interface MenuContribution {
  readonly command: string;
  readonly when?: string;
  readonly group?: string;
}

interface ViewContribution {
  readonly id: string;
  readonly name: string;
}

interface ViewsWelcomeContribution {
  readonly view: string;
  readonly contents: string;
  readonly when?: string;
}

interface ConfigProperty {
  readonly type?: string;
  readonly description?: string;
  readonly markdownDescription?: string;
  readonly scope?: string;
  readonly enum?: readonly string[];
  readonly enumDescriptions?: readonly string[];
  readonly default?: unknown;
}

interface ExtensionPackage {
  readonly activationEvents: readonly string[];
  readonly extensionKind: readonly string[];
  readonly capabilities?: {
    readonly untrustedWorkspaces?: {
      readonly supported?: string;
      readonly restrictedConfigurations?: readonly string[];
    };
  };
  readonly contributes: {
    readonly commands: readonly CommandContribution[];
    readonly configuration: {
      readonly properties: Record<string, ConfigProperty>;
    };
    readonly views: {
      readonly fallow: readonly ViewContribution[];
    };
    readonly menus: {
      readonly "view/title": readonly MenuContribution[];
      readonly commandPalette: readonly MenuContribution[];
    };
    readonly viewsWelcome: readonly ViewsWelcomeContribution[];
  };
}

const pkg = JSON.parse(
  readFileSync(resolve(__dirname, "../package.json"), "utf8"),
) as ExtensionPackage;

const command = (id: string): CommandContribution | undefined =>
  pkg.contributes.commands.find((entry) => entry.command === id);

const viewTitleCommand = (id: string): MenuContribution | undefined =>
  pkg.contributes.menus["view/title"].find((entry) => entry.command === id);

const commandPaletteEntry = (id: string): MenuContribution | undefined =>
  pkg.contributes.menus.commandPalette.find((entry) => entry.command === id);

describe("package.json extension host", () => {
  it("runs beside the workspace so platform backends match local and remote hosts", () => {
    expect(pkg.extensionKind).toEqual(["workspace"]);
  });
});

describe("package.json activation events", () => {
  const clientSource = readFileSync(resolve(__dirname, "../src/client.ts"), "utf8");
  const selectorLanguages = [...clientSource.matchAll(/\{ scheme: "file", language: "([\w-]+)" \}/g)]
    .map((match) => match[1])
    .filter((language): language is string => language !== undefined);

  it("does not search the whole workspace tree at startup", () => {
    for (const event of pkg.activationEvents) {
      expect(event).not.toContain("**");
    }
  });

  it("activates for a project with a root manifest or a root Fallow config", () => {
    expect(pkg.activationEvents).toEqual(
      expect.arrayContaining([
        "workspaceContains:package.json",
        "workspaceContains:.fallowrc.json",
        "workspaceContains:.fallowrc.jsonc",
        "workspaceContains:fallow.toml",
        "workspaceContains:.fallow.toml",
      ]),
    );
  });

  it("activates when a source file of the language server opens, so a monorepo with no root manifest still works", () => {
    // JSON is left out: a JSON file opens in almost every workspace, so it
    // cannot tell a JavaScript project from any other folder.
    const sourceLanguages = selectorLanguages.filter((language) => language !== "json");
    expect(sourceLanguages.length).toBeGreaterThan(0);
    for (const language of sourceLanguages) {
      expect(pkg.activationEvents).toContain(`onLanguage:${language}`);
    }
    expect(pkg.activationEvents).not.toContain("onLanguage:json");
  });
});

describe("package.json view title menus", () => {
  it("shows run analysis before results are loaded", () => {
    expect(viewTitleCommand("fallow.analyze")).toMatchObject({
      when: "(view == fallow.deadCode || view == fallow.duplication) && !fallow.hasAnalyzed",
      group: "navigation",
    });
  });

  it("shows reload analysis after results are loaded", () => {
    expect(viewTitleCommand("fallow.reloadAnalysis")).toMatchObject({
      when: "(view == fallow.deadCode || view == fallow.duplication) && fallow.hasAnalyzed",
      group: "navigation",
    });
  });

  it("keeps the reload command out of the command palette", () => {
    expect(commandPaletteEntry("fallow.reloadAnalysis")).toMatchObject({
      when: "false",
    });
    expect(commandPaletteEntry("fallow.analyze")).toBeUndefined();
  });

  it("contributes team-shareable muted diagnostic categories as resource settings", () => {
    const setting = pkg.contributes.configuration.properties["fallow.diagnostics.mutedCategories"];

    expect(setting?.default).toEqual([]);
    expect(setting?.scope).toBe("resource");
    expect(setting?.markdownDescription).toContain(".vscode/settings.json");
    expect(setting?.markdownDescription).toContain("CI and `fallow dead-code` still report");
  });
});

describe("package.json remote config trust setting", () => {
  it("keeps lspPath machine-controlled and restricted in untrusted workspaces", () => {
    const setting = pkg.contributes.configuration.properties["fallow.lspPath"];

    expect(setting?.default).toBe("");
    expect(setting?.scope).toBe("machine");
    expect(pkg.capabilities?.untrustedWorkspaces?.restrictedConfigurations).toEqual(
      expect.arrayContaining(["fallow.lspPath", "fallow.codeConfig", "fallow.allowRemoteExtends"]),
    );
  });

  it("keeps remote config trust machine-controlled", () => {
    const setting = pkg.contributes.configuration.properties["fallow.allowRemoteExtends"];

    expect(setting?.default).toBe(false);
    expect(setting?.scope).toBe("machine");
    expect(setting?.markdownDescription).toContain("trusted");
  });

  it("keeps code config trust machine-controlled and gated on workspace trust", () => {
    const setting = pkg.contributes.configuration.properties["fallow.codeConfig"];

    expect(setting?.default).toBe("deny");
    expect(setting?.scope).toBe("machine");
    expect(setting?.enum).toEqual(["deny", "allow"]);
    expect(pkg.capabilities?.untrustedWorkspaces?.supported).toBe("limited");
  });
});

describe("package.json security candidates contributions", () => {
  const securityView = pkg.contributes.views.fallow.find((view) => view.id === "fallow.security");
  const securityWelcome = pkg.contributes.viewsWelcome.filter(
    (entry) => entry.view === "fallow.security",
  );
  const securitySetting = pkg.contributes.configuration.properties["fallow.security.enabled"];

  it("contributes both view/title menu states for the scan command, gated on the opt-in", () => {
    const entries = pkg.contributes.menus["view/title"].filter(
      (entry) => entry.command === "fallow.analyzeSecurity",
    );
    expect(entries.map((entry) => entry.when)).toEqual([
      "view == fallow.security && fallow.security.enabled && !fallow.hasAnalyzedSecurity",
      "view == fallow.security && fallow.security.enabled && fallow.hasAnalyzedSecurity",
    ]);
    // The scan button is hidden while the feature is disabled rather than
    // nagging the user to enable it on click.
    for (const entry of entries) {
      expect(entry.when).toContain("fallow.security.enabled");
    }
  });

  it("contributes an opt-in setting defaulting to false", () => {
    expect(securitySetting?.default).toBe(false);
    expect(securitySetting?.markdownDescription).toBeTruthy();
  });

  it("frames every security string as a candidate, never a confirmed vulnerability", () => {
    const strings = [
      securityView?.name ?? "",
      command("fallow.analyzeSecurity")?.title ?? "",
      securitySetting?.markdownDescription ?? "",
      ...securityWelcome.map((entry) => entry.contents),
    ].filter((value) => value.length > 0);

    expect(strings.length).toBeGreaterThan(0);

    for (const value of strings) {
      const lower = value.toLowerCase();
      // Every surface must name them as candidates.
      expect(lower).toContain("candidate");
      // "vulnerabilit"/"confirmed" may only appear in honest negations
      // ("never confirmed vulnerabilities", "NOT verified vulnerabilities");
      // a positive claim that these ARE vulnerabilities/confirmed is forbidden.
      if (lower.includes("vulnerabilit") || lower.includes("confirmed")) {
        const negated = /\b(?:never|not|un\w+|no)\b/.test(lower);
        expect(negated, `unframed security claim: ${value}`).toBe(true);
      }
    }
  });
});

describe("package.json license commands", () => {
  it("keeps the startup probe off by default (does not shell out on activation)", () => {
    const properties = pkg.contributes.configuration.properties as Record<
      string,
      { readonly default?: unknown }
    >;
    expect(properties["fallow.license.refreshOnStartup"]?.default).toBe(false);
    expect(properties["fallow.license.showStatusBar"]?.default).toBe(true);
  });
});

describe("package.json feature enable links", () => {
  const cases = [
    { view: "fallow.security", when: "!fallow.security.enabled", command: "fallow.enableSecurity" },
    { view: "fallow.health", when: "!fallow.health.enabled", command: "fallow.enableHealth" },
  ] as const;

  // `workbench.action.openSettings` with a query can freeze the Settings
  // editor in Grok Build (formerly Cursor) (#4553). The disabled-state links turn the setting on
  // directly, so they never open the Settings editor.
  it.each(cases)("links the disabled $view welcome to $command", (entry) => {
    const welcome = pkg.contributes.viewsWelcome.find(
      (item) => item.view === entry.view && item.when === entry.when,
    );
    expect(welcome?.contents).toContain(`(command:${entry.command})`);
    expect(welcome?.contents).not.toContain("command:fallow.openSettings");
  });

  it.each(cases)("contributes $command and hides it from the palette once on", (entry) => {
    expect(command(entry.command)?.title).toMatch(/^Fallow: /);
    expect(commandPaletteEntry(entry.command)?.when).toBe(entry.when);
  });
});
