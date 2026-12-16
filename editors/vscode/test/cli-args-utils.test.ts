import { describe, expect, it } from "vitest";
import { buildWorkspacesArgs } from "../src/cli-args-utils.js";

describe("buildWorkspacesArgs", () => {
  it("lists the workspaces as JSON", () => {
    expect(buildWorkspacesArgs(false)).toEqual(["project", "workspaces", "--format", "json", "--quiet"]);
  });

  it("includes --allow-remote-extends when the setting is on", () => {
    const args = buildWorkspacesArgs(true);
    expect(args).toContain("--allow-remote-extends");
  });

});
