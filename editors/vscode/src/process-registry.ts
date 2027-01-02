import { execFile, type ChildProcess } from "node:child_process";
import * as path from "node:path";

const taskkillExecutable = (): string => {
  const systemRoot = process.env.SystemRoot || process.env.WINDIR;
  return systemRoot ? path.join(systemRoot, "System32", "taskkill.exe") : "taskkill.exe";
};

export interface RegisterChildOptions {
  readonly detached?: boolean;
}

interface RegisteredChildMeta {
  readonly detached: boolean;
}

/**
 * Tracks every `fallow` child process spawned by the extension (analysis, audit,
 * health, security, fix, workspaces, and license invocations) so they can be
 * killed on extension deactivation.
 *
 * Without this, a window reload mid-analysis orphans the process: on Windows it
 * can keep file handles open on the project directory. Each spawn site registers
 * its child immediately and unregisters it from BOTH the `close` and `error`
 * handlers, so a finished process never lingers in the map.
 */
const activeChildren = new Map<ChildProcess, RegisteredChildMeta>();

/** Track a freshly spawned child so {@link killActiveChildren} can reach it. */
export const registerChild = (child: ChildProcess, options: RegisterChildOptions = {}): void => {
  activeChildren.set(child, { detached: options.detached === true });
};

/** Drop a child once it has exited (settled via its `close` or `error` event). */
export const unregisterChild = (child: ChildProcess): void => {
  activeChildren.delete(child);
};

/**
 * Terminate one tracked child process (and its process group when spawned
 * detached on POSIX, or its process tree via `taskkill` on Windows) so a
 * `.bin/fallow` launcher shim cannot orphan its Rust child.
 */
export const terminateChild = (child: ChildProcess, detached: boolean): void => {
  if (child.exitCode !== null) {
    return;
  }

  if (process.platform === "win32") {
    if (child.pid !== undefined) {
      execFile(
        taskkillExecutable(),
        ["/PID", String(child.pid), "/T", "/F"],
        { windowsHide: true },
        (error) => {
          if (error) {
            try {
              child.kill();
            } catch {
              // The child may have already exited.
            }
          }
        },
      );
      return;
    }
    try {
      child.kill();
    } catch {
      // The child may have already exited.
    }
    return;
  }

  if (detached && child.pid !== undefined) {
    try {
      process.kill(-child.pid, "SIGTERM");
      return;
    } catch {
      // Fall back to signaling the child directly if the process group is gone.
    }
  }

  try {
    child.kill("SIGTERM");
  } catch {
    // The process may have already exited between the iteration and the kill;
    // there is nothing actionable to do during teardown.
  }
};

/**
 * Terminate every tracked child and clear the registry. Called from
 * `deactivate()` so a window reload or extension shutdown does not orphan an
 * in-flight analysis. Errors from `kill` (e.g. the process already exited) are
 * swallowed: deactivation must never throw.
 */
export const killActiveChildren = (): void => {
  for (const [child, meta] of activeChildren) {
    terminateChild(child, meta.detached);
  }
  activeChildren.clear();
};

/** Test-only: number of children currently tracked. */
export const activeChildCount = (): number => activeChildren.size;
