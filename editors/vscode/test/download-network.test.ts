import { EventEmitter } from "node:events";
import { beforeEach, describe, expect, it, vi } from "vitest";

// Isolated mocks (own file) so the node:https response faker does not perturb
// download.test.ts / download-lock.test.ts. This file exercises the network
// fetch path: fetchReleaseForExtension -> httpsGet -> withRedirects, and the
// downloadBinary / downloadCliBinary error handling above it.
type FakeResponse = EventEmitter & {
  statusCode?: number;
  headers?: Record<string, string>;
  resume?: () => void;
  destroy?: (err?: Error) => void;
};

// The body the mock https.get hands back, plus the response shape. A test sets
// `body` for the 200 path, `statusCode` for the non-200 reject path, or
// `headers.location` (with a 3xx code) for the redirect path.
const httpsState = vi.hoisted(() => ({
  body: "" as string,
  statusCode: 200 as number,
  headers: {} as Record<string, string>,
  responses: [] as Array<{
    statusCode: number;
    headers?: Record<string, string>;
    body?: string;
  }>,
  requestedUrls: [] as string[],
  lastRequest: null as { setTimeout: ReturnType<typeof vi.fn>; destroy: ReturnType<typeof vi.fn> } | null,
  lastResponse: null as FakeResponse | null,
}));

vi.mock("node:https", () => ({
  get: (url: string, _opts: unknown, cb: (res: FakeResponse) => void) => {
    httpsState.requestedUrls.push(url);
    const next = httpsState.responses.shift();
    const statusCode = next?.statusCode ?? httpsState.statusCode;
    const headers = next?.headers ?? httpsState.headers;
    const body = next?.body ?? httpsState.body;
    const response = Object.assign(new EventEmitter(), {
      statusCode,
      headers: { ...headers },
      resume: vi.fn(),
      destroy: vi.fn(),
    });
    const request = Object.assign(new EventEmitter(), { setTimeout: vi.fn(), destroy: vi.fn() });
    httpsState.lastResponse = response;
    httpsState.lastRequest = request;
    // Deliver the response on a microtask so listeners attached synchronously
    // inside withRedirects / httpsGet are registered before data flows.
    queueMicrotask(() => {
      cb(response);
      if (statusCode >= 200 && statusCode < 300) {
        response.emit("data", Buffer.from(body));
        response.emit("end");
      }
    });
    return request;
  },
}));

// Empty fs: no installed binary, so getManagedBinaryPath returns null and the
// download path is always taken. createWriteStream must never run because no
// asset is ever resolved in these tests.
vi.mock("node:fs", () => ({
  existsSync: () => false,
  readFileSync: () => {
    throw new Error("ENOENT");
  },
  writeFileSync: () => {},
  unlinkSync: () => {},
  mkdirSync: () => {},
  chmodSync: () => {},
  openSync: () => 3,
  writeSync: () => {},
  closeSync: () => {},
  statSync: () => {
    throw new Error("ENOENT");
  },
  createWriteStream: () => {
    throw new Error("createWriteStream should not be called in these tests");
  },
}));

vi.mock("node:os", () => ({
  platform: () => "darwin",
  arch: () => "arm64",
}));

const showInformationMessage = vi.fn();
const showErrorMessage = vi.fn();
const showWarningMessage = vi.fn();

vi.mock("vscode", () => ({
  extensions: {
    getExtension: () => ({ packageJSON: { version: "2.26.0" } }),
  },
  window: {
    withProgress: (
      _opts: unknown,
      task: (progress: unknown, token: unknown) => Promise<unknown>,
    ) =>
      task(undefined, {
        isCancellationRequested: false,
        onCancellationRequested: () => ({ dispose: () => {} }),
      }),
    showInformationMessage: (...args: unknown[]) => showInformationMessage(...args),
    // The default undefined return means promptAfterDownloadFailure sees no
    // "Retry" choice, so the loop bails after a single attempt.
    showErrorMessage: (...args: unknown[]) => showErrorMessage(...args),
    showWarningMessage: (...args: unknown[]) => showWarningMessage(...args),
  },
  commands: { executeCommand: vi.fn() },
  ProgressLocation: { Notification: 15 },
}));

import { downloadBinary, downloadCliBinary } from "../src/download.js";

const fakeContext = { globalStorageUri: { fsPath: "/storage" } } as never;

const reset = (): void => {
  httpsState.body = "";
  httpsState.statusCode = 200;
  httpsState.headers = {};
  httpsState.responses = [];
  httpsState.requestedUrls = [];
  showInformationMessage.mockReset();
  showErrorMessage.mockReset();
  showWarningMessage.mockReset();
};

const releaseBody = (assets: ReadonlyArray<{ name: string }>): string =>
  JSON.stringify({
    tag_name: "v2.26.0",
    assets: assets.map((a) => ({
      name: a.name,
      browser_download_url: `https://example.test/${a.name}`,
      digest: "sha256:" + "0".repeat(64),
    })),
  });

describe("downloadCliBinary network error paths", () => {
  beforeEach(reset);

  it("returns null and prompts when the release contains no matching CLI asset", async () => {
    // Valid 200 release JSON, but no fallow-darwin-arm64 asset in it.
    httpsState.body = releaseBody([{ name: "fallow-linux-x64-gnu" }]);

    const result = await downloadCliBinary(fakeContext);

    expect(result).toBeNull();
    expect(showErrorMessage).toHaveBeenCalledTimes(1);
    expect(showErrorMessage.mock.calls[0][0]).toContain("no CLI binary found for");
  });

  it("returns null and prompts on a non-200 release response", async () => {
    // withRedirects rejects with `HTTP <code>` on any 4xx; the rejection
    // propagates through fetchReleaseForExtension to the outer catch.
    httpsState.statusCode = 404;

    const result = await downloadCliBinary(fakeContext);

    expect(result).toBeNull();
    expect(showErrorMessage).toHaveBeenCalledTimes(1);
    expect(showErrorMessage.mock.calls[0][0]).toContain("failed to download CLI binary");
    expect(showErrorMessage.mock.calls[0][0]).toContain("HTTP 404");
  });

  it("returns null and prompts when the release body is malformed JSON", async () => {
    // A moved endpoint / proxy HTML body: 200 with a non-JSON payload. The
    // JSON.parse SyntaxError propagates to the outer catch.
    httpsState.body = "not json";

    const result = await downloadCliBinary(fakeContext);

    expect(result).toBeNull();
    expect(showErrorMessage).toHaveBeenCalledTimes(1);
    expect(showErrorMessage.mock.calls[0][0]).toContain("failed to download CLI binary");
  });

  it("returns null and prompts on a redirect loop instead of recursing forever", async () => {
    // Every response 302s back to itself; the depth cap must reject.
    httpsState.statusCode = 302;
    httpsState.headers = { location: "https://example.test/loop" };

    const result = await downloadCliBinary(fakeContext);

    expect(result).toBeNull();
    expect(showErrorMessage).toHaveBeenCalledTimes(1);
    expect(showErrorMessage.mock.calls[0][0]).toContain("Too many redirects");
  });

  it("resolves relative redirect Location headers against the request URL", async () => {
    httpsState.responses = [
      { statusCode: 302, headers: { location: "/repositories/1/releases/tags/v2.26.0" } },
      { statusCode: 200, body: releaseBody([{ name: "fallow-linux-x64-gnu" }]) },
    ];

    const result = await downloadCliBinary(fakeContext);

    expect(result).toBeNull();
    expect(httpsState.requestedUrls).toEqual([
      "https://api.github.com/repos/fallow-rs/fallow/releases/tags/v2.26.0",
      "https://api.github.com/repositories/1/releases/tags/v2.26.0",
    ]);
  });

  it("rejects malformed redirect Location headers with a clear error", async () => {
    httpsState.responses = [{ statusCode: 302, headers: { location: "http://[" } }];

    const result = await downloadCliBinary(fakeContext);

    expect(result).toBeNull();
    expect(showErrorMessage).toHaveBeenCalledTimes(1);
    expect(showErrorMessage.mock.calls[0][0]).toContain("Invalid redirect location");
  });

  it("rejects release API responses larger than 5 MB", async () => {
    httpsState.body = "x".repeat(5 * 1024 * 1024 + 1);

    const result = await downloadCliBinary(fakeContext);

    expect(result).toBeNull();
    expect(showErrorMessage).toHaveBeenCalledTimes(1);
    expect(showErrorMessage.mock.calls[0][0]).toContain("exceeded 5 MB");
    expect(httpsState.lastResponse?.destroy).toHaveBeenCalled();
    expect(httpsState.lastRequest?.destroy).toHaveBeenCalled();
  });

  it("rejects release API responses whose content-length exceeds 5 MB", async () => {
    httpsState.headers = { "content-length": String(5 * 1024 * 1024 + 1) };
    httpsState.body = "{}";

    const result = await downloadCliBinary(fakeContext);

    expect(result).toBeNull();
    expect(showErrorMessage).toHaveBeenCalledTimes(1);
    expect(showErrorMessage.mock.calls[0][0]).toContain("exceeded 5 MB");
    expect(httpsState.lastResponse?.destroy).toHaveBeenCalled();
    expect(httpsState.lastRequest?.destroy).toHaveBeenCalled();
  });
});

describe("downloadBinary network error paths", () => {
  beforeEach(reset);

  it("returns null and prompts when the release contains no matching LSP asset", async () => {
    httpsState.body = releaseBody([{ name: "fallow-lsp-linux-x64-gnu" }]);

    const result = await downloadBinary(fakeContext);

    expect(result).toBeNull();
    expect(showErrorMessage).toHaveBeenCalledTimes(1);
    expect(showErrorMessage.mock.calls[0][0]).toContain("no LSP binary found for");
  });

});
