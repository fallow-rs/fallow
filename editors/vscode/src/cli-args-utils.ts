interface CommonScopeArgs {
  readonly changedSince: string;
  readonly workspace?: string;
  readonly configPath: string;
}

/** Narrow a parsed CLI JSON envelope to the structured-error shape. */
export const isStructuredError = (value: unknown): value is { error: true; message?: string } =>
  typeof value === "object" &&
  value !== null &&
  "error" in value &&
  (value as { error: unknown }).error === true;

export const appendAllowRemoteExtends = (args: string[], enabled: boolean): void => {
  if (enabled) args.push("--allow-remote-extends");
};

export const buildWorkspacesArgs = (allowRemoteExtends: boolean): string[] => {
  const args = ["project", "workspaces", "--format", "json", "--quiet"];
  appendAllowRemoteExtends(args, allowRemoteExtends);
  return args;
};

/** Append the project-scope flags shared by every analysis command. */
export const appendCommonScopeArgs = (args: string[], options: CommonScopeArgs): void => {
  if (options.changedSince) {
    args.push("--changed-since", options.changedSince);
  }
  if (options.workspace) {
    args.push("--workspace", options.workspace);
  }
  if (options.configPath) {
    args.push("--config", options.configPath);
  }
};
