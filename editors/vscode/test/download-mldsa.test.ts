import { generateKeyPairSync, sign } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { ml_dsa65 } from "@noble/post-quantum/ml-dsa.js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// The ML-DSA-65 layer of the managed-binary check, with real Ed25519 and
// ML-DSA-65 test keys on a real temporary directory.

vi.mock("vscode", () => ({
  extensions: { getExtension: () => undefined },
  window: {},
  workspace: { getConfiguration: () => ({ get: (_key: string, fallback: unknown) => fallback }) },
}));

import {
  mldsaRequired,
  untrustedBinaryReason,
  verifyBinarySignatureWithKeys,
} from "../src/download.js";

const BINARY = Buffer.from("fallow test binary");

const testKeys = (seed: number) => {
  const ed25519 = generateKeyPairSync("ed25519");
  const mldsa65 = ml_dsa65.keygen(new Uint8Array(32).fill(seed));
  const ed25519Raw = ed25519.publicKey.export({ format: "der", type: "spki" }).subarray(-32);
  return {
    keys: { ed25519: Buffer.from(ed25519Raw), mldsa65: mldsa65.publicKey },
    signEd25519: (data: Buffer): Buffer => sign(null, data, ed25519.privateKey),
    signMldsa65: (data: Buffer): Buffer => Buffer.from(ml_dsa65.sign(data, mldsa65.secretKey)),
  };
};

let dir: string;
let binaryPath: string;

beforeEach(() => {
  dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-vscode-mldsa-"));
  binaryPath = path.join(dir, "fallow-lsp");
  fs.writeFileSync(binaryPath, BINARY);
});

afterEach(() => {
  fs.rmSync(dir, { recursive: true, force: true });
});

const writeSignatures = (ed25519: Buffer | null, mldsa65: Buffer | null): void => {
  if (ed25519) fs.writeFileSync(`${binaryPath}.sig`, ed25519);
  if (mldsa65) fs.writeFileSync(`${binaryPath}.mldsa65.sig`, mldsa65);
};

describe("mldsaRequired", () => {
  it("requires an ML-DSA-65 signature unconditionally, including when the version is unknown", () => {
    expect(mldsaRequired(null)).toBe(true);
    for (const version of [
      "3.53.0",
      "v3.53.0",
      "3.52.9",
      "2.26.0",
      "3.53.1",
      "3.54.0",
      "v3.54.0",
      "3.54.0-rc.1",
      "4.0.0",
      "3.53.0-rc.1",
      "3.52.0-x",
      "3.53.0+build",
      "",
      "3.54",
      "latest",
      "3.54.0.1",
    ]) {
      expect(mldsaRequired(version), version).toBe(true);
    }
  });
});

describe("verifyBinarySignatureWithKeys", () => {
  it("accepts a binary with two valid signatures at every version", () => {
    const signer = testKeys(1);
    writeSignatures(signer.signEd25519(BINARY), signer.signMldsa65(BINARY));
    for (const version of [null, "3.53.0", "3.54.0"]) {
      expect(verifyBinarySignatureWithKeys(binaryPath, version, signer.keys)).toBe(true);
    }
  });

  it("refuses an ML-DSA-65 signature of another key", () => {
    const signer = testKeys(1);
    writeSignatures(signer.signEd25519(BINARY), testKeys(2).signMldsa65(BINARY));
    for (const version of [null, "3.53.0", "3.54.0"]) {
      expect(verifyBinarySignatureWithKeys(binaryPath, version, signer.keys)).toBe(false);
    }
  });

  it("refuses a tampered or truncated ML-DSA-65 signature", () => {
    const signer = testKeys(1);
    const mldsa = signer.signMldsa65(BINARY);
    mldsa[200] ^= 1;
    writeSignatures(signer.signEd25519(BINARY), mldsa);
    expect(verifyBinarySignatureWithKeys(binaryPath, null, signer.keys)).toBe(false);
    writeSignatures(null, signer.signMldsa65(BINARY).subarray(0, 3308));
    expect(verifyBinarySignatureWithKeys(binaryPath, null, signer.keys)).toBe(false);
  });

  it("refuses changed binary bytes", () => {
    const signer = testKeys(1);
    writeSignatures(signer.signEd25519(BINARY), signer.signMldsa65(BINARY));
    fs.writeFileSync(binaryPath, Buffer.from("changed"));
    expect(verifyBinarySignatureWithKeys(binaryPath, null, signer.keys)).toBe(false);
  });

  it("refuses a bad Ed25519 signature next to a valid ML-DSA-65 signature", () => {
    const signer = testKeys(1);
    writeSignatures(testKeys(2).signEd25519(BINARY), signer.signMldsa65(BINARY));
    expect(verifyBinarySignatureWithKeys(binaryPath, null, signer.keys)).toBe(false);
  });

  it("refuses a missing ML-DSA-65 signature for any known version", () => {
    const signer = testKeys(1);
    writeSignatures(signer.signEd25519(BINARY), null);
    for (const version of ["3.53.0", "2.26.0", "3.54.0"]) {
      expect(verifyBinarySignatureWithKeys(binaryPath, version, signer.keys)).toBe(false);
    }
  });

  it("refuses Ed25519 alone when the version is unknown", () => {
    const signer = testKeys(1);
    writeSignatures(signer.signEd25519(BINARY), null);
    expect(verifyBinarySignatureWithKeys(binaryPath, null, signer.keys)).toBe(false);
  });
});

describe("cross-implementation vector", () => {
  // tests/fixtures/release-signing/mldsa65-node-vector.json holds a signature
  // that the release signing script made with node:crypto. The bundled
  // verifier must accept it, so both sides use pure ML-DSA-65 with an empty
  // context.
  const vector = JSON.parse(
    fs.readFileSync(
      path.join(__dirname, "../../../tests/fixtures/release-signing/mldsa65-node-vector.json"),
      "utf8",
    ),
  ) as { message_utf8: string; public_key_hex: string; signature_hex: string };

  it("accepts the signature that the release signing script made", () => {
    const message = Buffer.from(vector.message_utf8, "utf8");
    fs.writeFileSync(binaryPath, message);
    const ed25519 = generateKeyPairSync("ed25519");
    const keys = {
      ed25519: Buffer.from(ed25519.publicKey.export({ format: "der", type: "spki" }).subarray(-32)),
      mldsa65: new Uint8Array(Buffer.from(vector.public_key_hex, "hex")),
    };
    const mldsa = Buffer.from(vector.signature_hex, "hex");
    writeSignatures(sign(null, message, ed25519.privateKey), mldsa);
    expect(verifyBinarySignatureWithKeys(binaryPath, "3.54.0", keys)).toBe(true);

    mldsa[0] ^= 1;
    writeSignatures(null, mldsa);
    expect(verifyBinarySignatureWithKeys(binaryPath, "3.54.0", keys)).toBe(false);
  });
});

describe("untrustedBinaryReason", () => {
  it("names the missing signature file of an installed binary", () => {
    expect(untrustedBinaryReason(binaryPath)).toBe("has no Ed25519 signature");
    writeSignatures(Buffer.from("ed25519"), null);
    expect(untrustedBinaryReason(binaryPath)).toBe("has no ML-DSA-65 signature");
    writeSignatures(null, Buffer.from("mldsa65"));
    expect(untrustedBinaryReason(binaryPath)).toBe("failed release signature verification");
  });
});
