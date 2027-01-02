import valid from "semver/functions/valid";
import { execFile } from "node:child_process";
import { createHash, createPublicKey, randomUUID, verify } from "node:crypto";
import { ml_dsa65 } from "@noble/post-quantum/ml-dsa.js";
import * as fs from "node:fs";
import type { ClientRequest, IncomingMessage } from "node:http";
import * as https from "node:https";
import * as os from "node:os";
import * as path from "node:path";
import { promisify } from "node:util";
// VS Code injects this module into the extension host at runtime.
// fallow-ignore-next-line unlisted-dependency
import * as vscode from "vscode";
import { getExecutableExtension } from "./binary-utils.js";
import { getAutoDownload } from "./config.js";
import { hostLinuxLibc, type LinuxLibc } from "./libc.js";
import { openSettingsSearch } from "./openSettings.js";

const GITHUB_REPO = "fallow-rs/fallow";
const LSP_BINARY_NAME = "fallow-lsp";
const CLI_BINARY_NAME = "fallow";
const VERSION_FILE = ".fallow-version";
const SIGNATURE_SUFFIX = ".sig";
const MLDSA65_SIGNATURE_SUFFIX = ".mldsa65.sig";
// An untrusted SHA-256 marker that older installs carry. The extension only
// deletes it, so a stale marker never sits next to a signed binary.
const SHA256_SUFFIX = ".sha256";
// Records the release target of the installed binary, so a host that needs
// another target (an Alpine host with a glibc binary from an earlier version)
// downloads the matching binary instead of reusing one that cannot start.
const TARGET_SUFFIX = ".target";
const UNTRUSTED_BINARY_HINT =
  " Fallow does not install it. Set fallow.lspPath to a fallow-lsp binary that you trust (the extension uses the fallow CLI next to it), then reload the window.";

// Cross-process install lock. Multiple VS Code windows share one global-storage
// `bin/` directory, so a simultaneous post-release restore would otherwise have
// every window download to the same final paths at once. On Windows the loser of
// that race fails with EPERM/EBUSY/EACCES because the target is already open
// (issue #1091). The lock serializes installs to a single window; the others
// wait, then reuse what the winner installed.
const INSTALL_LOCK_FILE = ".install.lock";
// Longer than any realistic single-binary download, so a slow-but-live install
// is never mistaken for a crashed one. The atomic temp+rename keeps even a
// stolen-lock race from corrupting the binary.
const STALE_LOCK_MS = 120_000;
const LOCK_POLL_MS = 200;
// Hard ceiling on waiting for a sibling before stealing the lock, to guarantee
// forward progress even if a holder's clock or mtime is pathological.
const LOCK_MAX_WAIT_MS = 180_000;

// Per-process counter so concurrent temp paths within one process never collide.
let tempCounter = 0;
const BINARY_SIGNING_PUBLIC_KEY = Buffer.from([
  131, 78, 111, 215, 115, 51, 230, 238, 223, 119, 147, 71, 199, 16, 172, 180, 3, 210, 216, 35, 77,
  85, 159, 94, 215, 200, 126, 85, 42, 222, 11, 209,
]);
const ED25519_SPKI_HEADER = Buffer.from([
  0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
]);
// Raw 1952-byte ML-DSA-65 public key of the release signatures, as hex.
// `scripts/signing-key-parity.mjs` checks that every verifier holds the same key.
const MLDSA65_PUBLIC_KEY_HEX = [
  "4c48de0f1acf20ada796c8ab150711c85fe6bc6150700f3351a0954b120decce",
  "df3313f1ed909ab7e777f8e04737ac0e545728aea7caf36567efcf6896a56b0d",
  "4e0eb58eb3763066b80ec5d150de68bd8d970930d956552966062a7a8e71c218",
  "e680760d983ebcf29e2343b235d9c0ea0715538b30d4d01988d47082542b8645",
  "a61701ba8ef754e83381093b3c3c05922918fd09e6714ec7acbf5b3cf0d2da9e",
  "87f800c5e9094b11c7e189fe13f0dcb81c2121d870065a7e1ea3d060aa598428",
  "0873fa7726e4bbd4930b7724f87b3881469d84ed3c36fa6485492e663f92fed9",
  "95b7b87feabb654f5f481a41152bf74c78c18e05d7c91c569abe16179baba0ea",
  "cd96778236ea5b39a23d576012417fd3c02688396ffc0b9da9f572ab7ee66fa1",
  "eb8f19ab1dd8be3cb2bf3c40ce90495aa5b233dc37fe02c949bdc834c9ecfe1b",
  "d238531449354c78f44ff57d755d7cd6b679962994811fd319657f87e41bc4eb",
  "c4f253907f8c128e7e5c02d221b3121eeef70248fa415038bcdfe27bdf728282",
  "8db6a78682b08cfd7329040166479831cd6f01309f623a1413e969886d3fbccf",
  "b8f219cb2c30a2dac8a053f16608b6c371b1fcf7434658daf93a36c21bc95c8c",
  "34663e38689105313fe19e7af8da7fe365f8af794495700744fa3568ad0193bd",
  "ff8d5e5cf9a0876204dd0e27f05d11b8ec1365fdca938d97647fee413e4c94d6",
  "21ce28ab7f7d7c66adb56a626b01af005131142080c1aa82e629081b9e8bb2d0",
  "1982d9671ab9f4e31a5f624aeefdcda143e94d4582da8a6435f817dd2c03f20e",
  "8b1f462631e4fc82f6dcd0146d7365d4ed7611bd3b5e541d8f989f9693c98dbe",
  "1492960908bfa9f03ebf1af5244af44a537bc80f8bfd7d18acc4177a7b736f81",
  "6b035e2f20f9494fc9025ae0e9034b3010c9293fccbd7da4c8f5add8e1e3a7cf",
  "3ac3df9fa049e4201fd7a85a24992e4a5de268f89f4cae9f9f15b78f798eb5e3",
  "aa5c89561ae4a294da473d7454881a6333faf6855f4248e95accfce40b9ca8ff",
  "8cfc725ada938df53140c9c653e5221864b6551676f156365c619ead85520459",
  "f83a83c6044c1741d85855375eeab48193a90b3f726369deaa49b83107ed7e6c",
  "4852162c9f54e67cadd9dbc245b9794f1d65ba0f2d706fbd5eee034dcd37bbd0",
  "6d2028bd30795d564a50ef993a9eed3a2735182c73820bfafa9944a607c88c5b",
  "c69e27e31a6b7f4d4a804c7df1d1cea0968aa1ade59b69d38239e8fcdba466ea",
  "805ef10af3909b6671b3b6387d89d463e7e14700163e03f8e3a62573bb94af43",
  "2f1dabdb346fc2ef879afec074d89f02e8dea509e754f5436da51a773510ec87",
  "377e864f54034f3ee45430803f0215a746bd23ea6a7369fb8ec39cdefc7a79d5",
  "d6236bd0721139b289c6ea445963e9301403ed730203155156e00b56df4ca632",
  "0e8bde8bda8160d9fa48927013838e70cb4bd8ba55ed5ecbaeec118cbbac42bf",
  "efbf5ee5e631bcc0ffbcfbe1c2a6b317fe4ac4d19a18f02485a8745072c24b2b",
  "a59387a4cd49b4566bd552755cabdfa1c81d962eea7194270ddd0a4f89e014f4",
  "37ea18fcabb332676b305ae4ea023aa4bfbf49b76d666f611df9c66869e485d0",
  "ea6aa5c7de0bd02739022fc03e0a1178966bbe08506ced844685c05682b63ba8",
  "1efc7fc2e9167a8b163b2bd68085803928e9cf0db08c2032dc865d763a22bc93",
  "768b6046621ffcf5a79c1bf61b8fd39c9d6554edd3d1df89008f38967feee52b",
  "c91f573f3497cb0d3ea783388d583cf40807f315bbd30cf11589e764c9f66dbb",
  "acd537088be5d7233eaef5b629b7dda513173a321160db4237c0747bc3cb1b3e",
  "2ea6b3af60de4d2cbf7755a7063b79063ce850ab2aed158c9e0ab24d446f3fe8",
  "08076044e7913d2a8b81232f6ddd60d200a4122de028c372cb59ccd553b8d2ee",
  "430d47a39b5eb8f64288e4e6661518f7be79c00ecd73b9cb88bb907221af96f7",
  "ebad12a438a027a869ace3859a299bad8ad234b5a0bf5a7de50e0240a7db63fb",
  "ca9374087031fff30a10ab0c73d77e7acc262e3e1e5eeea7573374901d9700cb",
  "7a8acff745ea7229a7bc85b3fa2e7dff006e189b20d8e8046c09d6dc8362c82f",
  "c6a4dab850ce308789aaa8d472c74011f2e4d36b596e03804b58f020833d1beb",
  "a34cc7d1c01048ac27adc36e0d00da9f1d0109cae726b77cb0a96646fed2f4f5",
  "b9d4aaf33392f01167d762f380af298279345eee66df697cb1cc3fdb96fdc578",
  "94ae744bb03f68843bf0925c683061c486724e246241ea6b7b21787c3ce5304f",
  "30b3af3b5bb30921c630ad3691c02a67d70b7a1ad0bf03b740325f67632d1f36",
  "dc2fbf880f0c50a2906a8beea98214e20953eaeb35823b94514e1c3cc34c2a48",
  "9bc0a1f014a4d87519e1bb36ffeafecb1bc47081b4b96f771c3d700d9ef44c59",
  "7635ab3dbaa1f0fb43397166d7e6ab0abfafe4a731cab9c2f1c666bf663882b5",
  "ae70a8b6f29dcb5f8f62a383c2e294c186b6ebaa4f148e348de578fb1e611573",
  "d1bbb2474313b66ba4a0755095eb716e3f486fd771dce3d3f780d6ac01be7fa7",
  "24f3ae5576b1fb0a306a1cddf1a5b92c98041fd199ee541b73814d2d18aad8b8",
  "79167820f92944e3f2e34e5f331cfea5cb17a88b5d06d2adfb53413d7fc1886c",
  "050bb39b367313f0e0a3c9d2db819149e03b71d0240ee8a33e2bf2c32e3ab089",
  "4d05c50d941edcf18aef5298603326c0fa91521e08a0044948486bd5db9bf2e6",
].join("");

/** The two public keys that check a release binary. */
interface ReleaseKeys {
  readonly ed25519: Buffer;
  readonly mldsa65: Uint8Array;
}

const RELEASE_KEYS: ReleaseKeys = {
  ed25519: BINARY_SIGNING_PUBLIC_KEY,
  mldsa65: Buffer.from(MLDSA65_PUBLIC_KEY_HEX, "hex"),
};

interface GithubRelease {
  readonly tag_name: string;
  readonly assets: ReadonlyArray<{
    readonly name: string;
    readonly browser_download_url: string;
  }>;
}

const REQUEST_HEADERS = { "User-Agent": "fallow-vscode" };
const EXTENSION_ID = "fallow-rs.fallow-vscode";

// A proxy can accept the connection and send no bytes. The socket may emit no error.
// Reject idle downloads so LSP startup does not wait indefinitely.
const REQUEST_TIMEOUT_MS = 30_000;
// GitHub asset URLs redirect once to the CDN; anything deeper is a
// misconfigured proxy or a loop, and unbounded recursion here never settles.
const MAX_REDIRECTS = 5;
const MAX_API_RESPONSE_BYTES = 5 * 1024 * 1024;
const MAX_DOWNLOAD_BYTES = 256 * 1024 * 1024;

/** Outcome of one locked LSP+CLI install attempt. */
type LspCliInstall =
  | { kind: "lsp-missing"; tag: string }
  | {
      kind: "ready";
      lspPath: string;
      lspDownloaded: boolean;
      cliPath: string | null;
      cliDownloaded: boolean;
      cliError: string | null;
      tag: string;
    };

/**
 * Map a platform, CPU architecture, and Linux C library to the release asset
 * target. `libc` applies only to Linux. A musl host, such as Alpine, needs the
 * `-musl` binary, because a glibc binary does not start there.
 */
export const platformTargetFor = (
  platform: NodeJS.Platform,
  arch: string,
  libc: LinuxLibc = "gnu",
): string | null => {
  if (platform === "darwin" && arch === "arm64") return "darwin-arm64";
  if (platform === "darwin" && arch === "x64") return "darwin-x64";
  if (platform === "linux" && arch === "x64") return `linux-x64-${libc}`;
  if (platform === "linux" && arch === "arm64") return `linux-arm64-${libc}`;
  if (platform === "win32" && arch === "arm64") return "win32-arm64-msvc";
  if (platform === "win32" && arch === "x64") return "win32-x64-msvc";

  return null;
};

const getPlatformTarget = (): string | null => {
  const platform = os.platform();
  return platformTargetFor(platform, os.arch(), platform === "linux" ? hostLinuxLibc() : "gnu");
};

const withRedirects = <T>(
  url: string,
  handleResponse: (response: IncomingMessage, destroyRequest: () => void) => Promise<T>,
  signal?: AbortSignal,
  redirectDepth = 0,
): Promise<T> =>
  new Promise((resolve, reject) => {
    let activeResponse: IncomingMessage | null = null;
    let request: ClientRequest | null = null;
    let requestAborted = false;
    const destroyRequest = (): void => {
      requestAborted = true;
      request?.destroy();
    };
    request = https.get(url, { headers: REQUEST_HEADERS, signal }, (response) => {
      activeResponse = response;
      if (
        response.statusCode &&
        response.statusCode >= 300 &&
        response.statusCode < 400 &&
        response.headers.location
      ) {
        response.resume();
        if (redirectDepth >= MAX_REDIRECTS) {
          reject(new Error(`Too many redirects (limit ${MAX_REDIRECTS})`));
          return;
        }
        let nextUrl: string;
        try {
          nextUrl = new URL(response.headers.location, url).toString();
        } catch {
          reject(new Error(`Invalid redirect location: ${response.headers.location}`));
          return;
        }
        withRedirects(nextUrl, handleResponse, signal, redirectDepth + 1).then(resolve, reject);
        return;
      }

      if (response.statusCode && response.statusCode >= 400) {
        response.resume();
        reject(new Error(`HTTP ${response.statusCode}`));
        return;
      }

      void handleResponse(response, destroyRequest).then(resolve, reject);
    });

    if (requestAborted) {
      request.destroy();
    }

    // Covers both a connection that never yields a response and a stall
    // mid-body. Destroying the *response* (when one exists) routes the failure
    // through the response 'error' handlers in httpsGet / httpsDownload so
    // their cleanup (partial-file unlink) runs; the completed-response guard
    // keeps a later keep-alive socket timeout from clobbering a finished
    // download.
    request.setTimeout(REQUEST_TIMEOUT_MS, () => {
      const timeoutError = new Error(`Download timed out after ${REQUEST_TIMEOUT_MS / 1000}s`);
      if (activeResponse) {
        if (!activeResponse.complete) {
          activeResponse.destroy(timeoutError);
        }
        return;
      }
      request?.destroy(timeoutError);
    });
    request.on("error", reject);
  });

const httpsGet = (url: string, signal?: AbortSignal): Promise<string> =>
  withRedirects(
    url,
    async (response, destroyRequest) => {
      const chunks: Buffer[] = [];
      let totalBytes = 0;
      let settled = false;

      return await new Promise<string>((resolve, reject) => {
        const fail = (err: Error): void => {
          if (settled) {
            return;
          }
          settled = true;
          reject(err);
        };
        const succeed = (body: string): void => {
          if (settled) {
            return;
          }
          settled = true;
          resolve(body);
        };

        response.on("error", fail);

        const contentLength = Number(response.headers?.["content-length"]);
        if (Number.isFinite(contentLength) && contentLength > MAX_API_RESPONSE_BYTES) {
          const err = new Error(
            `Release metadata response exceeded ${MAX_API_RESPONSE_BYTES / (1024 * 1024)} MB limit`,
          );
          fail(err);
          response.destroy(err);
          destroyRequest();
          return;
        }

        response.on("data", (chunk: Buffer | string) => {
          if (settled) {
            return;
          }
          const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
          totalBytes += buf.length;
          if (totalBytes > MAX_API_RESPONSE_BYTES) {
            const err = new Error(
              `Release metadata response exceeded ${MAX_API_RESPONSE_BYTES / (1024 * 1024)} MB limit`,
            );
            fail(err);
            response.destroy(err);
            destroyRequest();
            return;
          }
          chunks.push(buf);
        });
        response.on("end", () => succeed(Buffer.concat(chunks).toString()));
      });
    },
    signal,
  );

export const httpsDownload = (url: string, dest: string, signal?: AbortSignal): Promise<void> =>
  withRedirects(
    url,
    async (response, destroyRequest) =>
      await new Promise<void>((resolve, reject) => {
        const contentLength = Number(response.headers?.["content-length"]);
        if (Number.isFinite(contentLength) && contentLength > MAX_DOWNLOAD_BYTES) {
          const err = new Error(`Download exceeded ${MAX_DOWNLOAD_BYTES / (1024 * 1024)} MB limit`);
          // Attach an error listener before destroying the response so a
          // synchronous 'error' emission never crashes the extension host.
          response.on("error", () => {});
          response.destroy(err);
          destroyRequest();
          reject(err);
          return;
        }

        const file = fs.createWriteStream(dest);
        // Set once the whole body has reached disk, leaving only the descriptor
        // close outstanding. A socket error after that point describes a
        // connection this download is already done with.
        let bodyWritten = false;
        // Single-settlement guard across response errors, byte-limit overflow,
        // write-stream errors, and descriptor close completion.
        let settled = false;
        let totalBytes = 0;

        const fail = (err: Error, destroyResponse = false): void => {
          if (settled) {
            return;
          }
          settled = true;
          if (typeof file.once === "function") {
            file.once("close", () => {
              fs.unlink(dest, () => {});
            });
          }
          file.destroy();
          if (destroyResponse) {
            response.destroy(err);
            destroyRequest();
          }
          fs.unlink(dest, () => {});
          reject(err);
        };

        const succeed = (): void => {
          if (settled) {
            return;
          }
          settled = true;
          resolve();
        };

        // Guard the readable (response) stream as well: `pipe()` does not forward
        // a readable's errors to the writable, so a mid-download socket drop would
        // emit an unhandled `error` on `response` and crash the whole extension
        // host. Tear down the write stream, drop the partial file, and reject.
        response.on("error", (err) => {
          // A keep-alive socket can fail after the body is complete. Deleting a
          // finished download there would fail an install that had already
          // succeeded, so only report an error that truncated the file. The
          // listener stays attached: an unhandled 'error' would crash the host.
          if (bodyWritten) {
            return;
          }
          fail(err);
        });
        file.on("error", (err) => {
          fail(err);
        });

        response.pipe(file);
        response.on("data", (chunk: Buffer | string) => {
          if (settled) {
            return;
          }
          totalBytes += Buffer.isBuffer(chunk) ? chunk.length : Buffer.byteLength(chunk);
          if (totalBytes > MAX_DOWNLOAD_BYTES) {
            fail(
              new Error(`Download exceeded ${MAX_DOWNLOAD_BYTES / (1024 * 1024)} MB limit`),
              true,
            );
          }
        });
        // 'finish' only means the bytes reached the OS; the descriptor is still
        // open, and `close()` merely queues fs.close(fd) on the libuv
        // threadpool. Unix refuses to exec a file that any process holds open
        // for writing (ETXTBSY), and this very file is chmod'ed, renamed into
        // place and then spawned by the same extension host. Resolve from the
        // close callback so the descriptor is gone before the caller runs.
        file.on("finish", () => {
          if (settled) {
            return;
          }
          bodyWritten = true;
          file.close((err) => {
            // Measured on Node 22: a failed `fs.close` emits 'error' on the
            // stream first and only then runs this callback, with no error
            // argument. So a close failure rejects through the 'error' handler
            // above, which must stay for that reason, and this branch never
            // fires there. It remains as a guard for a runtime that reports the
            // failure here instead.
            if (err) {
              fail(err);
              return;
            }
            succeed();
          });
        });
      }),
    signal,
  );

// Matches the `.${name}.${pid}.${counter}.tmp` names minted by `uniqueTempPath`
// and the `.sig` / `.sha256` sidecars staged next to them. This naming is owned
// solely by the download path, so a match is never a valid installed binary.
const ORPHAN_TEMP_RE = /^\..+\.(\d+)\.\d+\.tmp(?:\.sig|\.mldsa65\.sig|\.sha256|\.target)?$/;

/**
 * Whether a process with this pid runs on this host. `kill(pid, 0)` sends no
 * signal: it fails with ESRCH for a pid that does not exist, and with EPERM for
 * a process of another user, which still runs. Pid 0 addresses the process
 * group, so it never names a download. The windows that share one global
 * storage folder run on one host, so their pids are comparable.
 */
const isProcessRunning = (pid: number): boolean => {
  if (pid <= 0) {
    return false;
  }
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return (err as NodeJS.ErrnoException).code === "EPERM";
  }
};

/**
 * Remove temp files left behind by a download that died (SIGKILL / crash /
 * reboot) between writing the temp file and renaming it into place. The
 * try/catch cleanup in `downloadAsset` only runs when the JS runtime reaches it,
 * so a hard kill leaks the temp permanently. The sweep runs outside the install
 * lock, so it spares each temp whose owner pid still runs: that temp can be a
 * live download of this window or of a sibling window.
 */
export const sweepOrphanTempFiles = (dir: string): void => {
  let entries: string[];
  try {
    entries = fs.readdirSync(dir);
  } catch {
    // Best-effort: a missing or unreadable dir has nothing to sweep.
    return;
  }
  for (const entry of entries) {
    const match = ORPHAN_TEMP_RE.exec(entry);
    if (!match || isProcessRunning(Number(match[1]))) {
      continue;
    }
    try {
      fs.unlinkSync(path.join(dir, entry));
    } catch {
      // Best-effort: a sibling window may have swept it first, or it is locked.
    }
  }
};

const getInstallDir = (context: vscode.ExtensionContext): string => {
  const dir = path.join(context.globalStorageUri.fsPath, "bin");
  if (!fs.existsSync(dir)) {
    fs.mkdirSync(dir, { recursive: true });
  }
  // Orphan cleanup is best-effort and its result never affects the returned
  // dir, so defer the synchronous `readdirSync` off the activation /
  // binary-resolution path: running it inline blocked the extension-host JS
  // thread on every `getInstallDir` call (notably slow on network-mounted
  // global storage). `setImmediate` fire-and-forget keeps the same single
  // thread but unblocks the caller.
  setImmediate(() => sweepOrphanTempFiles(dir));
  return dir;
};

const sleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

const getLockPath = (dir: string): string => path.join(dir, INSTALL_LOCK_FILE);

const createInstallLockToken = (): string => `${process.pid}:${randomUUID()}`;

type LockTokenRead =
  | { readonly kind: "missing" }
  | { readonly kind: "token"; readonly value: string }
  | { readonly kind: "unreadable" };

const readLockToken = (lockPath: string): LockTokenRead => {
  try {
    return { kind: "token", value: fs.readFileSync(lockPath, "utf8").trim() };
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === "ENOENT") {
      return { kind: "missing" };
    }
    return { kind: "unreadable" };
  }
};

const tryUnlinkLock = (lockPath: string): "removed" | "missing" | "failed" => {
  try {
    fs.unlinkSync(lockPath);
    return "removed";
  } catch (err) {
    return (err as NodeJS.ErrnoException).code === "ENOENT" ? "missing" : "failed";
  }
};

/**
 * Atomically create the install lock. `wx` opens with O_CREAT|O_EXCL, so exactly
 * one process across all windows can create the file. Returns false when another
 * window already holds it (EEXIST); rethrows other errors so the caller can fall
 * back to a lock-free install.
 */
export const tryAcquireInstallLock = (
  lockPath: string,
  token: string = createInstallLockToken(),
): boolean => {
  let created = false;
  try {
    const fd = fs.openSync(lockPath, "wx");
    created = true;
    try {
      fs.writeSync(fd, token);
    } finally {
      fs.closeSync(fd);
    }
    return true;
  } catch (err) {
    if (created) {
      // A failed owner write or close must not leave a fresh orphan lock that
      // makes later installs wait. Never remove a sibling's existing lock.
      const current = readLockToken(lockPath);
      if (
        current.kind === "unreadable" ||
        (current.kind === "token" && (current.value === "" || current.value === token))
      ) {
        tryUnlinkLock(lockPath);
      }
    } else if ((err as NodeJS.ErrnoException).code === "EEXIST") {
      return false;
    }
    throw err;
  }
};

/**
 * Release the install lock only if the file still carries `token`, so a slow
 * window whose stale lock was stolen cannot unlink the new holder's lock.
 */
export const releaseInstallLock = (
  lockPath: string,
  token: string,
): "removed" | "missing" | "mismatch" | "failed" => {
  const current = readLockToken(lockPath);
  if (current.kind === "missing") {
    return "missing";
  }
  if (current.kind !== "token" || current.value !== token) {
    return "mismatch";
  }
  return tryUnlinkLock(lockPath);
};

/** A lock whose mtime is older than the stale threshold was left by a crashed window. */
const isInstallLockStale = (lockPath: string): boolean => {
  try {
    return Date.now() - fs.statSync(lockPath).mtimeMs > STALE_LOCK_MS;
  } catch {
    // Vanished between checks: not stale, just gone.
    return false;
  }
};

/** An install in this window or a sibling window holds a live lock on this folder. */
const isInstallInProgress = (dir: string): boolean => {
  const lockPath = getLockPath(dir);
  return fs.existsSync(lockPath) && !isInstallLockStale(lockPath);
};

/**
 * Run `fn` while holding the cross-process install lock. Waits for a live sibling
 * to finish, steals a stale or long-overdue lock to guarantee progress, and
 * degrades to a lock-free run if the lock cannot be managed at all (e.g. a
 * read-only storage dir). Correctness never depends on the lock: callers
 * double-check the installed binary inside `fn` and publish atomically.
 */
export const withInstallLock = async <T>(dir: string, fn: () => Promise<T>): Promise<T> => {
  const lockPath = getLockPath(dir);
  const deadline = Date.now() + LOCK_MAX_WAIT_MS;

  for (;;) {
    const token = createInstallLockToken();
    let acquired = false;
    try {
      acquired = tryAcquireInstallLock(lockPath, token);
    } catch {
      // The lock cannot be created here. The atomic temp+rename install still
      // prevents corruption, so proceed without serialization.
      return fn();
    }

    if (acquired) {
      try {
        return await fn();
      } finally {
        releaseInstallLock(lockPath, token);
      }
    }

    if (isInstallLockStale(lockPath) || Date.now() >= deadline) {
      const observed = readLockToken(lockPath);
      if (observed.kind === "missing") {
        // The lock disappeared between open and read; sleep once before
        // retrying so a pathological filesystem cannot spin synchronously.
        await sleep(LOCK_POLL_MS);
        continue;
      }
      const stealOutcome =
        observed.kind === "token" && observed.value !== ""
          ? releaseInstallLock(lockPath, observed.value)
          : tryUnlinkLock(lockPath);
      if (stealOutcome === "failed") {
        // Cannot remove the stale or unreadable lock; degrade to a lock-free run.
        return fn();
      }
      if (stealOutcome === "mismatch") {
        // A sibling replaced the lock while we inspected it; wait for it.
        await sleep(LOCK_POLL_MS);
      }
      continue;
    }

    await sleep(LOCK_POLL_MS);
  }
};

const uniqueTempPath = (dir: string, name: string): string => {
  tempCounter += 1;
  return path.join(dir, `.${name}.${process.pid}.${tempCounter}.tmp`);
};

const fileDigestHex = (filePath: string): string =>
  createHash("sha256").update(fs.readFileSync(filePath)).digest("hex");

/** Publish a small sidecar (signature / target marker) by replacing any prior copy. */
const publishSidecar = (tempPath: string, finalPath: string): void => {
  try {
    if (fs.existsSync(finalPath)) {
      fs.unlinkSync(finalPath);
    }
  } catch {
    // Best-effort: rename below will surface a real failure.
  }
  fs.renameSync(tempPath, finalPath);
};

/**
 * Copy a published sidecar before an upgrade replaces it. A copy, not a move,
 * keeps the installed binary verifiable if the process dies before the publish.
 */
const backUpSidecar = (finalPath: string, backupPath: string): void => {
  if (fs.existsSync(finalPath)) {
    fs.copyFileSync(finalPath, backupPath);
  }
};

const readBytes = (filePath: string): Buffer => Buffer.from(fs.readFileSync(filePath));

/**
 * Undo the publish of one sidecar after the binary failed to land. Without a
 * backup, no sidecar existed before, so the new one describes a binary that
 * is not there. A sibling window that installs at the same time (after a
 * stolen lock) can have published its own sidecar since; that one stays.
 */
const restoreSidecar = (backupPath: string, finalPath: string, published: Buffer): void => {
  try {
    if (fs.existsSync(finalPath) && !readBytes(finalPath).equals(published)) {
      return;
    }
    if (fs.existsSync(backupPath)) {
      publishSidecar(backupPath, finalPath);
    } else if (fs.existsSync(finalPath)) {
      fs.unlinkSync(finalPath);
    }
  } catch {
    // Best-effort: an untrusted leftover only triggers a fresh download.
  }
};

/**
 * Atomically move a verified temp binary onto its final path. If the rename fails
 * because the target is locked (a sibling window's running LSP on Windows) but the
 * on-disk binary is already byte-identical to what we just verified, treat it as a
 * successful install instead of throwing (issue #1091).
 */
export const renameIntoPlace = (tempPath: string, finalPath: string): void => {
  try {
    fs.renameSync(tempPath, finalPath);
  } catch (err) {
    if (fs.existsSync(finalPath) && fileDigestHex(finalPath) === fileDigestHex(tempPath)) {
      try {
        fs.unlinkSync(tempPath);
      } catch {
        // Best-effort cleanup of the now-redundant temp copy.
      }
      return;
    }
    throw err;
  }
};

const getSignaturePath = (binaryPath: string): string => `${binaryPath}${SIGNATURE_SUFFIX}`;

const getMldsaSignaturePath = (binaryPath: string): string =>
  `${binaryPath}${MLDSA65_SIGNATURE_SUFFIX}`;

const getDigestPath = (binaryPath: string): string => `${binaryPath}${SHA256_SUFFIX}`;

const getTargetPath = (binaryPath: string): string => `${binaryPath}${TARGET_SUFFIX}`;

const removeFiles = (paths: string[]): void => {
  for (const candidate of paths) {
    try {
      if (fs.existsSync(candidate)) {
        fs.unlinkSync(candidate);
      }
    } catch {
      // Best-effort: a leftover temp file matches ORPHAN_TEMP_RE, so the next
      // orphan cleanup removes it.
    }
  }
};

const purgeManagedBinary = (binaryPath: string): void =>
  removeFiles([
    binaryPath,
    getSignaturePath(binaryPath),
    getMldsaSignaturePath(binaryPath),
    getDigestPath(binaryPath),
    getTargetPath(binaryPath),
  ]);

export const writeVersionMarker = (dir: string, version: string): void => {
  const tempPath = uniqueTempPath(dir, VERSION_FILE);
  try {
    fs.writeFileSync(tempPath, version, { encoding: "utf-8", flag: "wx" });
    fs.renameSync(tempPath, path.join(dir, VERSION_FILE));
  } catch {
    removeFiles([tempPath]);
    // Best-effort. Next activation falls back to --version.
  }
};

export const readVersionMarker = (dir: string): string | null => {
  try {
    return fs.readFileSync(path.join(dir, VERSION_FILE), "utf-8").trim() || null;
  } catch {
    return null;
  }
};

const execFileAsync = promisify(execFile);

/** Query the version of a fallow binary. Returns the version string or null.
 *  Async (`execFile`, not `execFileSync`) so the up-to-5s `--version` spawn runs
 *  off the extension-host JS thread; a sync spawn here blocks activation and
 *  every LSP restart. */
export const getBinaryVersion = async (binaryPath: string): Promise<string | null> => {
  try {
    const { stdout: output } = await execFileAsync(binaryPath, ["--version"], {
      timeout: 5000,
      encoding: "utf-8",
    });
    // Anchor to fallow's clap `--version` shape ("fallow 2.88.1",
    // "fallow-lsp 2.88.1", "fallow-mcp 2.88.1"). Matching a bare semver anywhere
    // in the output mistook unrelated numbers for the version: a resolved npm
    // shim that cannot find its platform binary, or a crash, can surface a Node
    // banner ("Node.js v22.22.1"), and the shim appends a "verified: ..." line;
    // any of those could win the old loose match and produce a bogus
    // version-mismatch warning. Require the binary-name prefix, and return null
    // (treated as "unknown") when no fallow version line is present.
    const version = /^fallow(?:-lsp|-mcp)?[ \t]+v?([0-9]\S*)[ \t]*$/m.exec(output)?.[1];
    return version && valid(version) ? version : null;
  } catch {
    return null;
  }
};

/**
 * True when a binary must carry an ML-DSA-65 signature. Every managed binary
 * requires both Ed25519 and ML-DSA-65 signatures; an absent or unauthenticated
 * version marker cannot relax verification.
 */
export const mldsaRequired = (_version: string | null = null): boolean => true;

/**
 * Check the detached signatures of a binary. Both the Ed25519 `.sig` and the
 * ML-DSA-65 `.mldsa65.sig` must exist and verify.
 */
export const verifyBinarySignatureWithKeys = (
  binaryPath: string,
  version: string | null,
  keys: ReleaseKeys,
): boolean => {
  try {
    const binaryBytes = fs.readFileSync(binaryPath);
    const signatureBytes = fs.readFileSync(getSignaturePath(binaryPath));

    const publicKey = createPublicKey({
      key: Buffer.concat([ED25519_SPKI_HEADER, keys.ed25519]),
      format: "der",
      type: "spki",
    });

    if (!verify(null, binaryBytes, publicKey, signatureBytes)) {
      return false;
    }

    const mldsaPath = getMldsaSignaturePath(binaryPath);
    if (!fs.existsSync(mldsaPath)) {
      return !mldsaRequired(version);
    }
    const mldsaSignature = fs.readFileSync(mldsaPath);
    return ml_dsa65.verify(
      new Uint8Array(mldsaSignature),
      new Uint8Array(binaryBytes),
      keys.mldsa65,
    );
  } catch {
    return false;
  }
};

export const verifyBinarySignature = (binaryPath: string, version: string | null = null): boolean =>
  verifyBinarySignatureWithKeys(binaryPath, version, RELEASE_KEYS);

/**
 * The release target of an installed binary. A binary without a target marker
 * comes from a version that downloaded only glibc binaries on Linux.
 */
const readInstalledTarget = (binaryPath: string): string | null => {
  try {
    const recorded = fs.readFileSync(getTargetPath(binaryPath), "utf-8").trim();
    if (recorded) {
      return recorded;
    }
  } catch {
    // No marker: fall back to the target that earlier versions downloaded.
  }
  return platformTargetFor(os.platform(), os.arch(), "gnu");
};

/** Why an installed binary did not pass `verifyBinarySignature`. */
export const untrustedBinaryReason = (binaryPath: string): string => {
  if (!fs.existsSync(getSignaturePath(binaryPath))) {
    return "has no Ed25519 signature";
  }
  if (!fs.existsSync(getMldsaSignaturePath(binaryPath))) {
    return "has no ML-DSA-65 signature";
  }
  return "failed release signature verification";
};

const ensureManagedBinaryTrusted = (
  binaryPath: string,
  label: string,
  outputChannel?: vscode.OutputChannel,
): boolean => {
  if (verifyBinarySignature(binaryPath)) {
    return true;
  }

  // A `.sha256` marker is not trusted: the GitHub release digest it holds
  // proves nothing against someone who can upload release assets.
  const reason = untrustedBinaryReason(binaryPath);
  outputChannel?.appendLine(`Fallow: installed ${label} binary ${reason}. Re-downloading.`);
  // While a sibling window installs, the binary and its signature can briefly
  // disagree. Leave the files to that install instead of deleting its result.
  if (!isInstallInProgress(path.dirname(binaryPath))) {
    purgeManagedBinary(binaryPath);
  }
  return false;
};

const getExtensionVersion = (): string | null => {
  const version = vscode.extensions.getExtension(EXTENSION_ID)?.packageJSON?.version as
    | string
    | undefined;
  return version?.trim() || null;
};

export const releaseApiUrlForVersion = (version: string | null): string =>
  version
    ? `https://api.github.com/repos/${GITHUB_REPO}/releases/tags/v${version}`
    : `https://api.github.com/repos/${GITHUB_REPO}/releases/latest`;

const normalizeReleaseVersion = (release: GithubRelease): string =>
  release.tag_name.replace(/^v/, "").trim();

const fetchReleaseForExtension = async (signal?: AbortSignal): Promise<GithubRelease> => {
  const releaseJson = await httpsGet(releaseApiUrlForVersion(getExtensionVersion()), signal);
  return JSON.parse(releaseJson) as GithubRelease;
};

interface InstalledBinaryOptions {
  readonly autoDownload: boolean;
  readonly versions: Map<string, string>;
}

export const matchesExtensionVersion = async (
  dir: string,
  binaryPath: string,
  label: string,
  outputChannel?: vscode.OutputChannel,
  options?: InstalledBinaryOptions,
): Promise<boolean> => {
  const extensionVersion = getExtensionVersion();
  if (!extensionVersion) {
    return true;
  }

  // The `--version` probe is authoritative, NOT the marker: the version marker
  // is shared across the LSP and CLI binaries (written once per successful
  // download), so a current marker does not prove THIS binary is current (a
  // stale leftover CLI can sit beside a freshly-downloaded LSP). The marker is
  // only a fallback when the binary cannot report its version. The probe is
  // async so the up-to-5s spawn never blocks the activation/restart thread.
  const markerVersion = readVersionMarker(dir);
  const binaryVersion = await getBinaryVersion(binaryPath);

  if (
    binaryVersion === extensionVersion ||
    (!binaryVersion && markerVersion === extensionVersion)
  ) {
    // A matching shared marker avoids a download after a timeout. Activation
    // must retry the probe before trusting this executable's version.
    if (binaryVersion) options?.versions.set(binaryPath, binaryVersion);
    return true;
  }

  outputChannel?.appendLine(
    `Fallow: installed ${label} binary is v${binaryVersion ?? markerVersion ?? "unknown"}, extension is v${extensionVersion}. Re-downloading.`,
  );
  // The stale binary stays on disk: it is still signature-verified,
  // a successful download replaces it and its sidecars atomically, and it is
  // the fallback while the GitHub Release for this extension version does not
  // exist yet (the VSIX is published minutes before that release). Purging
  // here left auto-updated installs with no binary at all in that window.
  return false;
};

/** An installed managed binary that passed signature verification, whatever its version. */
const getTrustedManagedBinaryPath = (
  context: vscode.ExtensionContext,
  binaryName: string,
  label: string,
  outputChannel?: vscode.OutputChannel,
): string | null => {
  const dir = getInstallDir(context);
  const binaryPath = path.join(dir, `${binaryName}${getExecutableExtension()}`);
  if (!fs.existsSync(binaryPath)) {
    return null;
  }

  const hostTarget = getPlatformTarget();
  const installedTarget = readInstalledTarget(binaryPath);
  if (hostTarget && installedTarget !== hostTarget) {
    // Keep the file: a successful download replaces it atomically.
    outputChannel?.appendLine(
      `Fallow: installed ${label} binary is for ${installedTarget ?? "an unknown target"}, this host needs ${hostTarget}. Re-downloading.`,
    );
    return null;
  }

  if (!ensureManagedBinaryTrusted(binaryPath, label, outputChannel)) {
    return null;
  }

  return binaryPath;
};

const getManagedBinaryPath = async (
  context: vscode.ExtensionContext,
  binaryName: string,
  label: string,
  outputChannel?: vscode.OutputChannel,
  options?: InstalledBinaryOptions,
): Promise<string | null> => {
  const binaryPath = getTrustedManagedBinaryPath(context, binaryName, label, outputChannel);
  if (!binaryPath) {
    return null;
  }

  if (options?.autoDownload === false) return binaryPath;
  if (
    !(await matchesExtensionVersion(
      getInstallDir(context),
      binaryPath,
      label,
      outputChannel,
      options,
    ))
  ) {
    return null;
  }

  return binaryPath;
};

/** The release fetch answered HTTP 404: the GitHub Release for this extension version is not published yet. */
export const isReleaseNotPublished = (err: unknown): boolean =>
  err instanceof Error && err.message === "HTTP 404";

const RELEASE_RETRY_DELAYS_MS = [5, 15, 30, 60].map((minutes) => minutes * 60 * 1000);

let releaseRetryTimer: ReturnType<typeof setTimeout> | null = null;
let releaseRetryAttempt = 0;
let releaseGapAnnounced = false;
let pendingReleaseNotice: string | null = null;

/** Stops a pending background retry and forgets the session state; called from `deactivate`. */
export const cancelReleaseRetry = (): void => {
  if (releaseRetryTimer) {
    clearTimeout(releaseRetryTimer);
    releaseRetryTimer = null;
  }
  releaseRetryAttempt = 0;
  releaseGapAnnounced = false;
  pendingReleaseNotice = null;
};

/**
 * Downloads the LSP and CLI for the extension version once the release exists,
 * without prompts or progress, then offers a restart. Runs at most once at a
 * time, with a bounded backoff; the next activation retries on its own anyway,
 * because the version check keeps failing until the new binary is in place.
 */
const scheduleReleaseRetry = (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
): boolean => {
  if (releaseRetryTimer || releaseRetryAttempt >= RELEASE_RETRY_DELAYS_MS.length) {
    return false;
  }
  // A one-time "Download" click is not consent to unattended downloads later.
  if (!getAutoDownload()) {
    return false;
  }
  const target = getPlatformTarget();
  if (!target) {
    return false;
  }
  const delay = RELEASE_RETRY_DELAYS_MS[releaseRetryAttempt];
  releaseRetryAttempt += 1;
  outputChannel?.appendLine(
    `Fallow: retrying the release download in ${Math.round(delay / 60000)} minutes.`,
  );
  releaseRetryTimer = setTimeout(() => {
    releaseRetryTimer = null;
    void retryReleaseDownload(context, target, outputChannel);
  }, delay);
  return true;
};

const retryReleaseDownload = async (
  context: vscode.ExtensionContext,
  target: string,
  outputChannel?: vscode.OutputChannel,
): Promise<void> => {
  if (!getAutoDownload()) {
    outputChannel?.appendLine(
      "Fallow: automatic download is disabled; the release retry stops here.",
    );
    return;
  }
  const dir = getInstallDir(context);
  try {
    const installed = await withInstallLock(dir, async (): Promise<string | null> => {
      if (await getManagedBinaryPath(context, LSP_BINARY_NAME, "LSP", outputChannel)) {
        return null;
      }
      const release = await fetchReleaseForExtension();
      const lspPath = await downloadAsset(release, LSP_BINARY_NAME, target, dir);
      if (!lspPath) {
        return null;
      }
      writeVersionMarker(dir, normalizeReleaseVersion(release));
      try {
        await downloadAsset(release, CLI_BINARY_NAME, target, dir);
      } catch (cliErr) {
        outputChannel?.appendLine(
          `Fallow: CLI download after the release retry failed: ${cliErr instanceof Error ? cliErr.message : String(cliErr)}`,
        );
      }
      return release.tag_name;
    });
    if (!installed) {
      return;
    }
    releaseRetryAttempt = 0;
    outputChannel?.appendLine(`Fallow: ${installed} downloaded in the background.`);
    const choice = await vscode.window.showInformationMessage(
      `Fallow: ${installed} is now installed. Restart the language server to use it.`,
      "Restart",
    );
    if (choice === "Restart") {
      await vscode.commands.executeCommand("fallow.restart");
    }
  } catch (err) {
    if (isReleaseNotPublished(err)) {
      if (!scheduleReleaseRetry(context, outputChannel)) {
        outputChannel?.appendLine(
          "Fallow: the release is still not published; the next window reload retries the download.",
        );
      }
      return;
    }
    outputChannel?.appendLine(
      `Fallow: background release download failed: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
};

/**
 * While the GitHub Release for this extension version is not published yet,
 * keep serving the installed, verified binary of the previous version.
 * Returns its path, or null when there is nothing installed to fall back to.
 */
const fallBackToInstalledBinary = (
  context: vscode.ExtensionContext,
  binaryName: string,
  label: string,
  outputChannel?: vscode.OutputChannel,
): string | null => {
  const stalePath = getTrustedManagedBinaryPath(context, binaryName, label, outputChannel);
  if (!stalePath) {
    return null;
  }
  const extensionVersion = getExtensionVersion() ?? "this version";
  outputChannel?.appendLine(
    `Fallow: release v${extensionVersion} is not published yet; using the installed ${label} binary at ${stalePath} until it is.`,
  );
  const scheduled = scheduleReleaseRetry(context, outputChannel);
  pendingReleaseNotice = `Fallow: release v${extensionVersion} is not published yet. Using the installed binaries until it is${scheduled || releaseRetryTimer ? "; the extension retries in the background" : ""}.`;
  return stalePath;
};

// A verified installation may still be too old. Announce continued use only
// once both executables have passed the activation check.
export const announceReleaseGap = (): void => {
  if (!releaseGapAnnounced && pendingReleaseNotice) {
    releaseGapAnnounced = true;
    void vscode.window.showInformationMessage(pendingReleaseNotice);
  }
};

export const getInstalledBinaryPath = (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
  options?: InstalledBinaryOptions,
): Promise<string | null> =>
  getManagedBinaryPath(context, LSP_BINARY_NAME, "LSP", outputChannel, options);

export const getInstalledCliPath = (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
  options?: InstalledBinaryOptions,
): Promise<string | null> =>
  getManagedBinaryPath(context, CLI_BINARY_NAME, "CLI", outputChannel, options);

/** Download a single binary asset from a GitHub release. Returns the dest path or null. */
const downloadAsset = async (
  release: GithubRelease,
  binaryName: string,
  target: string,
  dir: string,
  signal?: AbortSignal,
): Promise<string | null> => {
  const extension = getExecutableExtension();
  const assetName = `${binaryName}-${target}${extension}`;
  const asset = release.assets.find((a) => a.name === assetName);

  if (!asset) {
    return null;
  }

  const signatureAsset = release.assets.find(
    (candidate) => candidate.name === `${assetName}${SIGNATURE_SUFFIX}`,
  );
  // Every release since v2.45.1 signs each binary, and the extension only
  // downloads its own release version (or `latest`), so a missing signature
  // means the asset did not come from the release workflow. The GitHub asset
  // `digest` is no substitute: anyone who can upload the asset sets it.
  if (!signatureAsset) {
    throw new Error(
      `${assetName} has no Ed25519 signature in release ${release.tag_name}.${UNTRUSTED_BINARY_HINT}`,
    );
  }

  const releaseVersion = normalizeReleaseVersion(release);
  const mldsaAsset = release.assets.find(
    (candidate) => candidate.name === `${assetName}${MLDSA65_SIGNATURE_SUFFIX}`,
  );
  if (!mldsaAsset) {
    throw new Error(
      `${assetName} has no ML-DSA-65 signature in release ${release.tag_name}.${UNTRUSTED_BINARY_HINT}`,
    );
  }

  const destPath = path.join(dir, `${binaryName}${extension}`);
  const signaturePath = getSignaturePath(destPath);
  const digestPath = getDigestPath(destPath);
  const targetPath = getTargetPath(destPath);

  // Download and verify on unique temp paths, then publish atomically. Two
  // windows that reach this point concurrently (after a stolen or unavailable
  // lock) write to different temp files and never truncate the same in-use
  // binary, which is the Windows EPERM/EBUSY trigger from issue #1091.
  const tempBinary = uniqueTempPath(dir, binaryName);
  const tempSignature = getSignaturePath(tempBinary);
  const tempMldsaSignature = getMldsaSignaturePath(tempBinary);
  const tempTarget = getTargetPath(tempBinary);
  const backupBase = uniqueTempPath(dir, binaryName);
  const sidecars: Array<{ temp: string; final: string; backup: string }> = [
    { temp: tempSignature, final: signaturePath, backup: getSignaturePath(backupBase) },
    {
      temp: tempMldsaSignature,
      final: getMldsaSignaturePath(destPath),
      backup: getMldsaSignaturePath(backupBase),
    },
    { temp: tempTarget, final: targetPath, backup: getTargetPath(backupBase) },
  ];
  // The sidecars that this attempt published, with their bytes. A failure
  // puts the backups back, so the installed binary keeps the signature and
  // target that verify it.
  const replaced: Array<(typeof sidecars)[number] & { published: Buffer }> = [];

  try {
    await httpsDownload(asset.browser_download_url, tempBinary, signal);

    await httpsDownload(signatureAsset.browser_download_url, tempSignature, signal);
    await httpsDownload(mldsaAsset.browser_download_url, tempMldsaSignature, signal);

    // verifyBinarySignature reads the `.sig` and `.mldsa65.sig` siblings of
    // tempBinary, which are tempSignature and tempMldsaSignature.
    if (!verifyBinarySignature(tempBinary, releaseVersion)) {
      throw new Error(
        `${assetName} failed release signature verification.${UNTRUSTED_BINARY_HINT}`,
      );
    }

    if (os.platform() !== "win32") {
      fs.chmodSync(tempBinary, 0o755);
    }

    // Publish sidecars to their final paths BEFORE the binary, then rename the
    // binary last. A reader in another window gates on the binary existing, so
    // it never observes a binary without its signature. Each old sidecar is
    // copied first, so a failed rename can put it back.
    fs.writeFileSync(tempTarget, target, "utf-8");
    for (const sidecar of sidecars) {
      backUpSidecar(sidecar.final, sidecar.backup);
      const published = readBytes(sidecar.temp);
      replaced.push({ ...sidecar, published });
      publishSidecar(sidecar.temp, sidecar.final);
    }

    renameIntoPlace(tempBinary, destPath);
    removeFiles([digestPath]);
  } catch (error) {
    for (const sidecar of replaced) {
      restoreSidecar(sidecar.backup, sidecar.final, sidecar.published);
    }
    removeFiles([tempBinary, tempSignature, tempMldsaSignature, tempTarget]);
    throw error;
  }

  removeFiles(sidecars.map((sidecar) => sidecar.backup));
  return destPath;
};

const promptAfterDownloadFailure = async (message: string): Promise<boolean> => {
  const choice = await vscode.window.showErrorMessage(
    message,
    "Retry",
    "Open Settings",
    "Show Output",
  );

  if (choice === "Open Settings") {
    void openSettingsSearch("fallow");
  }

  if (choice === "Show Output") {
    void vscode.commands.executeCommand("fallow.showOutput");
  }

  return choice === "Retry";
};

const ensurePlatformTarget = (): string | null => {
  const target = getPlatformTarget();
  if (!target) {
    void vscode.window.showErrorMessage(
      `Fallow: unsupported platform ${os.platform()}-${os.arch()}`,
    );
    return null;
  }

  return target;
};

const downloadManagedBinary = async (
  context: vscode.ExtensionContext,
  binaryName: string,
  label: string,
  outputChannel?: vscode.OutputChannel,
): Promise<string | null> => {
  const target = ensurePlatformTarget();
  if (!target) {
    return null;
  }

  return vscode.window.withProgress(
    {
      location: vscode.ProgressLocation.Notification,
      title: `Fallow: Downloading ${label} binary...`,
      cancellable: true,
    },
    async (_progress, token) => {
      const aborter = new AbortController();
      const cancellation = token.onCancellationRequested(() => aborter.abort());
      try {
        for (;;) {
          if (token.isCancellationRequested) {
            return null;
          }
          const dir = getInstallDir(context);
          try {
            // The lock holds only for one download attempt; user prompts run
            // outside it so a modal never blocks a sibling window.
            const result = await withInstallLock(
              dir,
              async (): Promise<{ path: string; toast: string | null } | { tag: string }> => {
                // A sibling window may have installed it while we waited for the
                // lock; reuse it instead of downloading again.
                const existing = await getManagedBinaryPath(context, binaryName, label);
                if (existing) {
                  return { path: existing, toast: null };
                }

                const release = await fetchReleaseForExtension(aborter.signal);
                const binaryPath = await downloadAsset(
                  release,
                  binaryName,
                  target,
                  dir,
                  aborter.signal,
                );
                if (!binaryPath) {
                  return { tag: release.tag_name };
                }

                writeVersionMarker(dir, normalizeReleaseVersion(release));
                return {
                  path: binaryPath,
                  toast: `Fallow: ${label} ${release.tag_name} installed.`,
                };
              },
            );

            if ("tag" in result) {
              const shouldRetry = await promptAfterDownloadFailure(
                `Fallow: no ${label} binary found for ${target} in release ${result.tag}.`,
              );
              if (shouldRetry) {
                continue;
              }
              return null;
            }

            if (result.toast) {
              void vscode.window.showInformationMessage(result.toast);
            }
            return result.path;
          } catch (err) {
            // The user cancelled; the abort rejection is not a failure to report.
            if (token.isCancellationRequested) {
              return null;
            }
            if (isReleaseNotPublished(err)) {
              const stalePath = fallBackToInstalledBinary(
                context,
                binaryName,
                label,
                outputChannel,
              );
              if (stalePath) {
                return stalePath;
              }
            }
            const message = err instanceof Error ? err.message : String(err);
            const shouldRetry = await promptAfterDownloadFailure(
              `Fallow: failed to download ${label} binary: ${message}`,
            );
            if (!shouldRetry) {
              return null;
            }
          }
        }
      } finally {
        cancellation.dispose();
      }
    },
  );
};

export const downloadCliBinary = async (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
): Promise<string | null> => downloadManagedBinary(context, CLI_BINARY_NAME, "CLI", outputChannel);

export const downloadBinary = async (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
): Promise<string | null> => {
  const target = ensurePlatformTarget();
  if (!target) {
    return null;
  }

  return vscode.window.withProgress(
    {
      location: vscode.ProgressLocation.Notification,
      title: "Fallow: Downloading binaries...",
      cancellable: true,
    },
    async (_progress, token) => {
      const aborter = new AbortController();
      const cancellation = token.onCancellationRequested(() => aborter.abort());
      let cliRetried = false;

      try {
        for (;;) {
          if (token.isCancellationRequested) {
            return null;
          }
          const dir = getInstallDir(context);
          try {
            // One lock per attempt; prompts run outside the lock. The locked body
            // double-checks each binary so a sibling-installed copy is reused.
            const result = await withInstallLock(dir, async (): Promise<LspCliInstall> => {
              let lspPath = await getManagedBinaryPath(context, LSP_BINARY_NAME, "LSP");
              let lspDownloaded = false;
              let release: GithubRelease | null = null;

              if (!lspPath) {
                release = await fetchReleaseForExtension(aborter.signal);
                lspPath = await downloadAsset(
                  release,
                  LSP_BINARY_NAME,
                  target,
                  dir,
                  aborter.signal,
                );
                if (!lspPath) {
                  return { kind: "lsp-missing", tag: release.tag_name };
                }
                writeVersionMarker(dir, normalizeReleaseVersion(release));
                lspDownloaded = true;
              }

              let cliPath = await getManagedBinaryPath(context, CLI_BINARY_NAME, "CLI");
              let cliDownloaded = false;
              let cliError: string | null = null;

              if (!cliPath) {
                if (!release) {
                  release = await fetchReleaseForExtension(aborter.signal);
                }
                try {
                  cliPath = await downloadAsset(
                    release,
                    CLI_BINARY_NAME,
                    target,
                    dir,
                    aborter.signal,
                  );
                  cliDownloaded = cliPath !== null;
                } catch (cliErr) {
                  // A user cancel must stay silent, not surface as a CLI failure.
                  if (aborter.signal.aborted) {
                    throw cliErr;
                  }
                  cliError = cliErr instanceof Error ? cliErr.message : String(cliErr);
                }
              }

              const tag = release ? release.tag_name : (readVersionMarker(dir) ?? "");
              return {
                kind: "ready",
                lspPath,
                lspDownloaded,
                cliPath,
                cliDownloaded,
                cliError,
                tag,
              };
            });

            if (result.kind === "lsp-missing") {
              const shouldRetry = await promptAfterDownloadFailure(
                `Fallow: no LSP binary found for ${target} in release ${result.tag}.`,
              );
              if (shouldRetry) {
                continue;
              }
              return null;
            }

            if (!result.cliPath) {
              // CLI is best-effort: prompt once, then warn and keep the LSP.
              if (!cliRetried) {
                cliRetried = true;
                const reason = result.cliError
                  ? `Fallow: failed to download CLI binary: ${result.cliError}`
                  : `Fallow: no CLI binary found for ${target} in release ${result.tag}. Tree views and fix commands require the fallow CLI.`;
                const shouldRetry = await promptAfterDownloadFailure(reason);
                if (shouldRetry) {
                  continue;
                }
              }
              void vscode.window.showWarningMessage(
                `Fallow: LSP ${result.tag} installed. CLI binary is still missing, so tree views and fix commands need another CLI source.`,
              );
              return result.lspPath;
            }

            if (result.lspDownloaded || result.cliDownloaded) {
              void vscode.window.showInformationMessage(
                `Fallow: ${result.tag} installed (LSP + CLI).`,
              );
            }
            return result.lspPath;
          } catch (err) {
            // The user cancelled; the abort rejection is not a failure to report.
            if (token.isCancellationRequested) {
              return null;
            }
            if (isReleaseNotPublished(err)) {
              const stalePath = fallBackToInstalledBinary(
                context,
                LSP_BINARY_NAME,
                "LSP",
                outputChannel,
              );
              if (stalePath) {
                return stalePath;
              }
            }
            const message = err instanceof Error ? err.message : String(err);
            const shouldRetry = await promptAfterDownloadFailure(
              isReleaseNotPublished(err)
                ? `Fallow: release v${getExtensionVersion() ?? "?"} is not published yet and no earlier binary is installed. Retry in a few minutes.`
                : `Fallow: failed to download binaries: ${message}`,
            );
            if (!shouldRetry) {
              return null;
            }
          }
        }
      } finally {
        cancellation.dispose();
      }
    },
  );
};
