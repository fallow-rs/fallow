// GENERATED FILE. Do not edit by hand.
// Source: @noble/post-quantum@0.8.0, bundled by scripts/bundle-mldsa-verifier.mjs.
// Regenerate: node scripts/bundle-mldsa-verifier.mjs
//
// The MIT License (MIT)
//
// Copyright (c) 2024 Paul Miller (https://paulmillr.com)
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the “Software”), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED “AS IS”, WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
Object.defineProperty(exports, Symbol.toStringTag, { value: 'Module' });
// node_modules/@noble/hashes/utils.js
/**
* Checks if something is Uint8Array. Be careful: nodejs Buffer will return true.
* @param a - value to test
* @returns `true` when the value is a Uint8Array-compatible view.
* @example
* Check whether a value is a Uint8Array-compatible view.
* ```ts
* isBytes(new Uint8Array([1, 2, 3]));
* ```
*/
function isBytes(a) {
	return a instanceof Uint8Array || ArrayBuffer.isView(a) && a.constructor.name === "Uint8Array" && "BYTES_PER_ELEMENT" in a && a.BYTES_PER_ELEMENT === 1;
}
const atitle = (title) => title ? `"${title}" ` : "";
/**
* Asserts something is a non-negative integer.
* @param n - number to validate
* @param title - label included in thrown errors
* @returns The validated number.
* @throws On wrong argument types. {@link TypeError}
* @throws On wrong argument ranges or values. {@link RangeError}
* @example
* Validate a non-negative integer option.
* ```ts
* anumber(32, 'length');
* ```
*/
function anumber(n, title = "") {
	if (typeof n !== "number") throw new TypeError(atitle(title) + "expected number, got " + typeof n);
	if (!Number.isSafeInteger(n) || n < 0) throw new RangeError(atitle(title) + "expected integer >= 0, got " + n);
	return n;
}
/**
* Asserts something is a boolean.
* @param value - value to validate
* @param title - label included in thrown errors
* @returns The validated boolean.
* @throws On wrong argument types. {@link TypeError}
* @example
* Validate a boolean option.
* ```ts
* abool(true, 'enableXOF');
* ```
*/
function abool(value, title = "") {
	if (typeof value !== "boolean") throw new TypeError(atitle(title) + "expected boolean, got type=" + typeof value);
	return value;
}
/**
* Asserts something is Uint8Array.
* @param value - value to validate
* @param length - optional exact length constraint
* @param title - label included in thrown errors
* @returns The validated byte array.
* @throws On wrong argument types. {@link TypeError}
* @throws On wrong argument ranges or values. {@link RangeError}
* @example
* Validate that a value is a byte array.
* ```ts
* abytes(new Uint8Array([1, 2, 3]));
* ```
*/
function abytes(value, length, title = "") {
	if (isBytes(value) && (length === void 0 || value.length === length)) return value;
	if (length !== void 0) anumber(length, "length");
	const bytes = isBytes(value);
	const ofLen = length !== void 0 ? ` of length ${length}` : "";
	const got = bytes ? `length=${value.length}` : `type=${typeof value}`;
	const message = atitle(title) + "expected Uint8Array" + ofLen + ", got " + got;
	if (!bytes) throw new TypeError(message);
	throw new RangeError(message);
}
/**
* Asserts something is a wrapped hash constructor.
* @param h - hash constructor to validate
* @throws On wrong argument types or invalid hash wrapper shape. {@link TypeError}
* @throws On invalid hash metadata ranges or values. {@link RangeError}
* @throws If the hash metadata allows empty outputs or block sizes. {@link Error}
* @example
* Validate a callable hash wrapper.
* ```ts
* import { ahash } from '@noble/hashes/utils.js';
* import { sha256 } from '@noble/hashes/sha2.js';
* ahash(sha256);
* ```
*/
function ahash(h) {
	if (typeof h !== "function" || typeof h.create !== "function") throw new TypeError("expected hash wrapped by utils.createHasher");
	if (Object.prototype.hasOwnProperty.call(h, "tupleMode") && h.tupleMode) throw new TypeError("expected a byte-stream hash");
	anumber(h.outputLen);
	anumber(h.blockLen);
	if (h.outputLen < 1 || h.blockLen < 1) throw new Error("hash blockLen / outputLen must be >= 1");
}
/**
* Signed word view for SHA-3 and scrypt. Keep byte lengths full-width for large inputs.
* @param arr - source view with a four-byte-aligned offset
* @returns Signed view over the complete words in the source.
* @internal
*/
function _i32(arr) {
	return new Int32Array(arr.buffer, arr.byteOffset, Math.floor(arr.byteLength / 4));
}
/** Whether the current platform is little-endian. */
const isLE = /* @__PURE__ */ (() => new Uint8Array(new Uint32Array([287454020]).buffer)[0] === 68)();
/**
* Byte-swap operation for uint32 values.
* @param word - source word
* @returns Word with reversed byte order.
* @example
* Reverse the byte order of a 32-bit word.
* ```ts
* byteSwap(0x11223344);
* ```
*/
function byteSwap(word) {
	return word << 24 & 0xff000000 | word << 8 & 0xff0000 | word >>> 8 & 65280 | word >>> 24 & 255;
}
/**
* Byte-swaps every word of a Uint32Array in place.
* @param arr - array to mutate
* @returns The same array after mutation; callers pass live state arrays here.
* @example
* Reverse the byte order of every word in place.
* ```ts
* byteSwap32(new Uint32Array([0x11223344]));
* ```
*/
function byteSwap32(arr) {
	for (let i = 0; i < arr.length; i++) arr[i] = byteSwap(arr[i]);
	return arr;
}
/**
* Conditionally byte-swaps a Uint32Array on big-endian platforms.
* @param u - array to normalize for host endianness
* @returns Original or byte-swapped array depending on platform endianness.
*   On big-endian runtimes this mutates `u` in place via `byteSwap32(...)`.
* @example
* Normalize a word array for host endianness.
* ```ts
* swap32IfBE(new Uint32Array([0x11223344]));
* ```
*/
const swap32IfBE = isLE ? (u) => u : byteSwap32;
const hasHexBuiltin = /* @__PURE__ */ (() => typeof Uint8Array.from([]).toHex === "function" && typeof Uint8Array.fromHex === "function")();
const hexes = /* @__PURE__ */ Array.from({ length: 256 }, (_, i) => i.toString(16).padStart(2, "0"));
/**
* Convert byte array to hex string.
* Uses the built-in function when available and assumes it matches the tested
* fallback semantics.
* @param bytes - bytes to encode
* @returns Lowercase hexadecimal string.
* @throws On wrong argument types. {@link TypeError}
* @example
* Convert bytes to lowercase hexadecimal.
* ```ts
* bytesToHex(Uint8Array.from([0xca, 0xfe, 0x01, 0x23])); // 'cafe0123'
* ```
*/
function bytesToHex(bytes) {
	abytes(bytes);
	if (hasHexBuiltin) return bytes.toHex();
	const batch = [];
	let hex = "";
	for (const byte of bytes) {
		batch.push(hexes[byte]);
		if (batch.length === 4096) {
			hex += batch.join("");
			batch.length = 0;
		}
	}
	return hex + batch.join("");
}
/**
* Copies several Uint8Arrays into one.
* @param arrays - arrays to concatenate
* @returns Concatenated byte array.
* @throws On wrong argument types. {@link TypeError}
* @example
* Concatenate multiple byte arrays.
* ```ts
* concatBytes(new Uint8Array([1]), new Uint8Array([2]));
* ```
*/
function concatBytes(...arrays) {
	let sum = 0;
	for (let i = 0; i < arrays.length; i++) {
		const a = arrays[i];
		abytes(a);
		sum += a.length;
	}
	const res = new Uint8Array(sum);
	for (let i = 0, pad = 0; i < arrays.length; i++) {
		const a = arrays[i];
		res.set(a, pad);
		pad += a.length;
	}
	return res;
}
/**
* Cryptographically secure PRNG backed by `crypto.getRandomValues`.
* @param bytesLength - number of random bytes to generate
* @returns Random bytes.
* The platform `getRandomValues()` implementation still defines any
* single-call length cap, and this helper rejects oversize requests
* with a stable library `RangeError` instead of host-specific errors.
* @throws On wrong argument types. {@link TypeError}
* @throws On wrong argument ranges or values. {@link RangeError}
* @throws If the current runtime does not provide `crypto.getRandomValues`. {@link Error}
* @example
* Generate a fresh random key or nonce.
* ```ts
* const key = randomBytes(16);
* ```
*/
function randomBytes$1(bytesLength = 32) {
	anumber(bytesLength, "bytesLength");
	const cr = typeof globalThis === "object" ? globalThis.crypto : null;
	if (typeof cr?.getRandomValues !== "function") throw new Error("crypto.getRandomValues must be defined");
	if (bytesLength > 65536) throw new RangeError(`"bytesLength" expected <= 65536, got ${bytesLength}`);
	return cr.getRandomValues(new Uint8Array(bytesLength));
}

// node_modules/@noble/hashes/sha3.js
/**
* SHA3 (keccak) hash function, based on a new "Sponge function" design.
* Different from older hashes, the internal state is bigger than output size.
*
* Check out
* {@link https://nvlpubs.nist.gov/nistpubs/FIPS/NIST.FIPS.202.pdf | FIPS-202},
* {@link https://keccak.team/keccak.html | Website}, and
* {@link https://crypto.stackexchange.com/q/15727 | the differences between
* SHA-3 and Keccak}.
*
* Check out `sha3-addons` module for cSHAKE, k12, and others.
* @module
*/
const SHA3_IOTA = /* @__PURE__ */ (() => {
	const t = /* @__PURE__ */ new Int32Array(48);
	for (let round = 0, R = 1; round < 24; round++) for (let j = 0; j < 7; j++) {
		R = (R << 1 ^ (R >> 7) * 113) & 255;
		if (R & 2) {
			if (j === 0) t[round] ^= 1;
			else t[round + 24] ^= 1 << (1 << j - 1) - 1;
		}
	}
	return t;
})();
const SHA3_SCRATCH = /* @__PURE__ */ new Int32Array(50);
const rotl = (x, s) => x << s | x >>> 32 - s;
function keccakP1600BI(s, rounds) {
	const t = SHA3_SCRATCH;
	let v;
	let c0, c1, c2, c3, c4;
	let c5, c6, c7, c8, c9;
	let d0, d1, d2, d3, d4;
	let d5, d6, d7, d8, d9;
	let e0, e1, e2, e3, e4;
	c0 = s[0] ^ s[10] ^ s[20] ^ s[30] ^ s[40];
	c1 = s[1] ^ s[11] ^ s[21] ^ s[31] ^ s[41];
	c2 = s[2] ^ s[12] ^ s[22] ^ s[32] ^ s[42];
	c3 = s[3] ^ s[13] ^ s[23] ^ s[33] ^ s[43];
	c4 = s[4] ^ s[14] ^ s[24] ^ s[34] ^ s[44];
	c5 = s[5] ^ s[15] ^ s[25] ^ s[35] ^ s[45];
	c6 = s[6] ^ s[16] ^ s[26] ^ s[36] ^ s[46];
	c7 = s[7] ^ s[17] ^ s[27] ^ s[37] ^ s[47];
	c8 = s[8] ^ s[18] ^ s[28] ^ s[38] ^ s[48];
	c9 = s[9] ^ s[19] ^ s[29] ^ s[39] ^ s[49];
	const start = 24 - rounds;
	for (let round = start & -2; round < 24; round++) {
		if (round < start) t.set(s);
		else {
			const a = s, b = t;
			d0 = rotl(c3, 1) ^ c8;
			d1 = c2 ^ c9;
			d2 = rotl(c5, 1) ^ c0;
			d3 = c4 ^ c1;
			d4 = rotl(c7, 1) ^ c2;
			d5 = c6 ^ c3;
			d6 = rotl(c9, 1) ^ c4;
			d7 = c8 ^ c5;
			d8 = rotl(c1, 1) ^ c6;
			d9 = c0 ^ c7;
			e0 = a[0] ^ d0;
			e1 = rotl(a[12] ^ d2, 22);
			e2 = rotl(a[25] ^ d5, 22);
			e3 = rotl(a[37] ^ d7, 11);
			e4 = rotl(a[48] ^ d8, 7);
			v = e0 ^ e1 & e2 ^ SHA3_IOTA[round];
			b[0] = v;
			c0 = v;
			v = e1 ^ ~e2 & e3;
			b[2] = v;
			c2 = v;
			v = ~e2 ^ (e3 | e4);
			b[4] = v;
			c4 = v;
			v = e3 ^ e4 & e0;
			b[6] = v;
			c6 = v;
			v = e4 ^ (e0 | e1);
			b[8] = v;
			c8 = v;
			e0 = rotl(a[6] ^ d6, 14);
			e1 = rotl(a[18] ^ d8, 10);
			e2 = rotl(a[21] ^ d1, 2);
			e3 = rotl(a[33] ^ d3, 23);
			e4 = rotl(a[45] ^ d5, 31);
			v = e0 ^ e1 & e2;
			b[10] = v;
			c0 ^= v;
			v = e1 ^ (e2 | e3);
			b[12] = v;
			c2 ^= v;
			v = e2 ^ (~e3 | e4);
			b[14] = v;
			c4 ^= v;
			v = e3 ^ e4 & e0;
			b[16] = v;
			c6 ^= v;
			v = e4 ^ (e0 | e1);
			b[18] = v;
			c8 ^= v;
			e0 = rotl(a[3] ^ d3, 1);
			e1 = rotl(a[14] ^ d4, 3);
			e2 = rotl(a[27] ^ d7, 13);
			e3 = rotl(a[38] ^ d8, 4);
			e4 = rotl(a[40] ^ d0, 9);
			v = e0 ^ e1 & e2;
			b[20] = v;
			c0 ^= v;
			v = e1 ^ (e2 | e3);
			b[22] = v;
			c2 ^= v;
			v = e2 ^ e3 & e4;
			b[24] = v;
			c4 ^= v;
			v = e3 ^ (e4 | ~e0);
			b[26] = v;
			c6 ^= v;
			v = e4 ^ (e0 | e1);
			b[28] = v;
			c8 ^= v;
			e0 = rotl(a[9] ^ d9, 14);
			e1 = rotl(a[10] ^ d0, 18);
			e2 = rotl(a[22] ^ d2, 5);
			e3 = rotl(a[35] ^ d5, 8);
			e4 = rotl(a[46] ^ d6, 28);
			v = e0 ^ (e1 | e2);
			b[30] = v;
			c0 ^= v;
			v = e1 ^ e2 & ~e3;
			b[32] = v;
			c2 ^= v;
			v = e2 ^ e3 & e4;
			b[34] = v;
			c4 ^= v;
			v = e3 ^ (e4 | e0);
			b[36] = v;
			c6 ^= v;
			v = e4 ^ e0 & e1;
			b[38] = v;
			c8 ^= v;
			e0 = rotl(a[4] ^ d4, 31);
			e1 = rotl(a[17] ^ d7, 28);
			e2 = rotl(a[29] ^ d9, 20);
			e3 = rotl(a[31] ^ d1, 21);
			e4 = rotl(a[42] ^ d2, 1);
			v = e0 ^ e1 & e2;
			b[40] = v;
			c0 ^= v;
			v = e1 ^ (e2 | ~e3);
			b[42] = v;
			c2 ^= v;
			v = e2 ^ (e3 | e4);
			b[44] = v;
			c4 ^= v;
			v = e3 ^ e4 & e0;
			b[46] = v;
			c6 ^= v;
			v = e4 ^ (e0 | e1);
			b[48] = v;
			c8 ^= v;
			e0 = a[1] ^ d1;
			e1 = rotl(a[13] ^ d3, 22);
			e2 = rotl(a[24] ^ d4, 21);
			e3 = rotl(a[36] ^ d6, 10);
			e4 = rotl(a[49] ^ d9, 7);
			v = e0 ^ e1 & e2 ^ SHA3_IOTA[round + 24];
			b[1] = v;
			c1 = v;
			v = e1 ^ ~e2 & e3;
			b[3] = v;
			c3 = v;
			v = ~e2 ^ (e3 | e4);
			b[5] = v;
			c5 = v;
			v = e3 ^ e4 & e0;
			b[7] = v;
			c7 = v;
			v = e4 ^ (e0 | e1);
			b[9] = v;
			c9 = v;
			e0 = rotl(a[7] ^ d7, 14);
			e1 = rotl(a[19] ^ d9, 10);
			e2 = rotl(a[20] ^ d0, 1);
			e3 = rotl(a[32] ^ d2, 22);
			e4 = rotl(a[44] ^ d4, 30);
			v = e0 ^ e1 & e2;
			b[11] = v;
			c1 ^= v;
			v = e1 ^ (e2 | e3);
			b[13] = v;
			c3 ^= v;
			v = e2 ^ (~e3 | e4);
			b[15] = v;
			c5 ^= v;
			v = e3 ^ e4 & e0;
			b[17] = v;
			c7 ^= v;
			v = e4 ^ (e0 | e1);
			b[19] = v;
			c9 ^= v;
			e0 = a[2] ^ d2;
			e1 = rotl(a[15] ^ d5, 3);
			e2 = rotl(a[26] ^ d6, 12);
			e3 = rotl(a[39] ^ d9, 4);
			e4 = rotl(a[41] ^ d1, 9);
			v = e0 ^ e1 & e2;
			b[21] = v;
			c1 ^= v;
			v = e1 ^ (e2 | e3);
			b[23] = v;
			c3 ^= v;
			v = e2 ^ e3 & e4;
			b[25] = v;
			c5 ^= v;
			v = e3 ^ (e4 | ~e0);
			b[27] = v;
			c7 ^= v;
			v = e4 ^ (e0 | e1);
			b[29] = v;
			c9 ^= v;
			e0 = rotl(a[8] ^ d8, 13);
			e1 = rotl(a[11] ^ d1, 18);
			e2 = rotl(a[23] ^ d3, 5);
			e3 = rotl(a[34] ^ d4, 7);
			e4 = rotl(a[47] ^ d7, 28);
			v = e0 ^ (e1 | e2);
			b[31] = v;
			c1 ^= v;
			v = e1 ^ e2 & ~e3;
			b[33] = v;
			c3 ^= v;
			v = e2 ^ e3 & e4;
			b[35] = v;
			c5 ^= v;
			v = e3 ^ (e4 | e0);
			b[37] = v;
			c7 ^= v;
			v = e4 ^ e0 & e1;
			b[39] = v;
			c9 ^= v;
			e0 = rotl(a[5] ^ d5, 31);
			e1 = rotl(a[16] ^ d6, 27);
			e2 = rotl(a[28] ^ d8, 19);
			e3 = rotl(a[30] ^ d0, 20);
			e4 = rotl(a[43] ^ d3, 1);
			v = e0 ^ e1 & e2;
			b[41] = v;
			c1 ^= v;
			v = e1 ^ (e2 | ~e3);
			b[43] = v;
			c3 ^= v;
			v = e2 ^ (e3 | e4);
			b[45] = v;
			c5 ^= v;
			v = e3 ^ e4 & e0;
			b[47] = v;
			c7 ^= v;
			v = e4 ^ (e0 | e1);
			b[49] = v;
			c9 ^= v;
		}
		round++;
		{
			const a = t, b = s;
			d0 = rotl(c3, 1) ^ c8;
			d1 = c2 ^ c9;
			d2 = rotl(c5, 1) ^ c0;
			d3 = c4 ^ c1;
			d4 = rotl(c7, 1) ^ c2;
			d5 = c6 ^ c3;
			d6 = rotl(c9, 1) ^ c4;
			d7 = c8 ^ c5;
			d8 = rotl(c1, 1) ^ c6;
			d9 = c0 ^ c7;
			e0 = a[0] ^ d0;
			e1 = rotl(a[12] ^ d2, 22);
			e2 = rotl(a[25] ^ d5, 22);
			e3 = rotl(a[37] ^ d7, 11);
			e4 = rotl(a[48] ^ d8, 7);
			v = e0 ^ e1 & e2 ^ SHA3_IOTA[round];
			b[0] = v;
			c0 = v;
			v = e1 ^ ~e2 & e3;
			b[2] = v;
			c2 = v;
			v = ~e2 ^ (e3 | e4);
			b[4] = v;
			c4 = v;
			v = e3 ^ e4 & e0;
			b[6] = v;
			c6 = v;
			v = e4 ^ (e0 | e1);
			b[8] = v;
			c8 = v;
			e0 = rotl(a[6] ^ d6, 14);
			e1 = rotl(a[18] ^ d8, 10);
			e2 = rotl(a[21] ^ d1, 2);
			e3 = rotl(a[33] ^ d3, 23);
			e4 = rotl(a[45] ^ d5, 31);
			v = e0 ^ e1 & e2;
			b[10] = v;
			c0 ^= v;
			v = e1 ^ (e2 | e3);
			b[12] = v;
			c2 ^= v;
			v = e2 ^ (~e3 | e4);
			b[14] = v;
			c4 ^= v;
			v = e3 ^ e4 & e0;
			b[16] = v;
			c6 ^= v;
			v = e4 ^ (e0 | e1);
			b[18] = v;
			c8 ^= v;
			e0 = rotl(a[3] ^ d3, 1);
			e1 = rotl(a[14] ^ d4, 3);
			e2 = rotl(a[27] ^ d7, 13);
			e3 = rotl(a[38] ^ d8, 4);
			e4 = rotl(a[40] ^ d0, 9);
			v = e0 ^ e1 & e2;
			b[20] = v;
			c0 ^= v;
			v = e1 ^ (e2 | e3);
			b[22] = v;
			c2 ^= v;
			v = e2 ^ e3 & e4;
			b[24] = v;
			c4 ^= v;
			v = e3 ^ (e4 | ~e0);
			b[26] = v;
			c6 ^= v;
			v = e4 ^ (e0 | e1);
			b[28] = v;
			c8 ^= v;
			e0 = rotl(a[9] ^ d9, 14);
			e1 = rotl(a[10] ^ d0, 18);
			e2 = rotl(a[22] ^ d2, 5);
			e3 = rotl(a[35] ^ d5, 8);
			e4 = rotl(a[46] ^ d6, 28);
			v = e0 ^ (e1 | e2);
			b[30] = v;
			c0 ^= v;
			v = e1 ^ e2 & ~e3;
			b[32] = v;
			c2 ^= v;
			v = e2 ^ e3 & e4;
			b[34] = v;
			c4 ^= v;
			v = e3 ^ (e4 | e0);
			b[36] = v;
			c6 ^= v;
			v = e4 ^ e0 & e1;
			b[38] = v;
			c8 ^= v;
			e0 = rotl(a[4] ^ d4, 31);
			e1 = rotl(a[17] ^ d7, 28);
			e2 = rotl(a[29] ^ d9, 20);
			e3 = rotl(a[31] ^ d1, 21);
			e4 = rotl(a[42] ^ d2, 1);
			v = e0 ^ e1 & e2;
			b[40] = v;
			c0 ^= v;
			v = e1 ^ (e2 | ~e3);
			b[42] = v;
			c2 ^= v;
			v = e2 ^ (e3 | e4);
			b[44] = v;
			c4 ^= v;
			v = e3 ^ e4 & e0;
			b[46] = v;
			c6 ^= v;
			v = e4 ^ (e0 | e1);
			b[48] = v;
			c8 ^= v;
			e0 = a[1] ^ d1;
			e1 = rotl(a[13] ^ d3, 22);
			e2 = rotl(a[24] ^ d4, 21);
			e3 = rotl(a[36] ^ d6, 10);
			e4 = rotl(a[49] ^ d9, 7);
			v = e0 ^ e1 & e2 ^ SHA3_IOTA[round + 24];
			b[1] = v;
			c1 = v;
			v = e1 ^ ~e2 & e3;
			b[3] = v;
			c3 = v;
			v = ~e2 ^ (e3 | e4);
			b[5] = v;
			c5 = v;
			v = e3 ^ e4 & e0;
			b[7] = v;
			c7 = v;
			v = e4 ^ (e0 | e1);
			b[9] = v;
			c9 = v;
			e0 = rotl(a[7] ^ d7, 14);
			e1 = rotl(a[19] ^ d9, 10);
			e2 = rotl(a[20] ^ d0, 1);
			e3 = rotl(a[32] ^ d2, 22);
			e4 = rotl(a[44] ^ d4, 30);
			v = e0 ^ e1 & e2;
			b[11] = v;
			c1 ^= v;
			v = e1 ^ (e2 | e3);
			b[13] = v;
			c3 ^= v;
			v = e2 ^ (~e3 | e4);
			b[15] = v;
			c5 ^= v;
			v = e3 ^ e4 & e0;
			b[17] = v;
			c7 ^= v;
			v = e4 ^ (e0 | e1);
			b[19] = v;
			c9 ^= v;
			e0 = a[2] ^ d2;
			e1 = rotl(a[15] ^ d5, 3);
			e2 = rotl(a[26] ^ d6, 12);
			e3 = rotl(a[39] ^ d9, 4);
			e4 = rotl(a[41] ^ d1, 9);
			v = e0 ^ e1 & e2;
			b[21] = v;
			c1 ^= v;
			v = e1 ^ (e2 | e3);
			b[23] = v;
			c3 ^= v;
			v = e2 ^ e3 & e4;
			b[25] = v;
			c5 ^= v;
			v = e3 ^ (e4 | ~e0);
			b[27] = v;
			c7 ^= v;
			v = e4 ^ (e0 | e1);
			b[29] = v;
			c9 ^= v;
			e0 = rotl(a[8] ^ d8, 13);
			e1 = rotl(a[11] ^ d1, 18);
			e2 = rotl(a[23] ^ d3, 5);
			e3 = rotl(a[34] ^ d4, 7);
			e4 = rotl(a[47] ^ d7, 28);
			v = e0 ^ (e1 | e2);
			b[31] = v;
			c1 ^= v;
			v = e1 ^ e2 & ~e3;
			b[33] = v;
			c3 ^= v;
			v = e2 ^ e3 & e4;
			b[35] = v;
			c5 ^= v;
			v = e3 ^ (e4 | e0);
			b[37] = v;
			c7 ^= v;
			v = e4 ^ e0 & e1;
			b[39] = v;
			c9 ^= v;
			e0 = rotl(a[5] ^ d5, 31);
			e1 = rotl(a[16] ^ d6, 27);
			e2 = rotl(a[28] ^ d8, 19);
			e3 = rotl(a[30] ^ d0, 20);
			e4 = rotl(a[43] ^ d3, 1);
			v = e0 ^ e1 & e2;
			b[41] = v;
			c1 ^= v;
			v = e1 ^ (e2 | ~e3);
			b[43] = v;
			c3 ^= v;
			v = e2 ^ (e3 | e4);
			b[45] = v;
			c5 ^= v;
			v = e3 ^ e4 & e0;
			b[47] = v;
			c7 ^= v;
			v = e4 ^ (e0 | e1);
			b[49] = v;
			c9 ^= v;
		}
	}
}
function unshuffle32(x) {
	let t = (x ^ x >>> 1) & 572662306;
	x ^= t ^ t << 1;
	t = (x ^ x >>> 2) & 0xc0c0c0c;
	x ^= t ^ t << 2;
	t = (x ^ x >>> 4) & 0xf000f0;
	x ^= t ^ t << 4;
	t = (x ^ x >>> 8) & 65280;
	return x ^ t ^ t << 8;
}
function shuffle32(x) {
	let t = (x ^ x >>> 8) & 65280;
	x ^= t ^ t << 8;
	t = (x ^ x >>> 4) & 0xf000f0;
	x ^= t ^ t << 4;
	t = (x ^ x >>> 2) & 0xc0c0c0c;
	x ^= t ^ t << 2;
	t = (x ^ x >>> 1) & 572662306;
	return x ^ t ^ t << 1;
}
function toBI(s, words) {
	for (let i = 0; i < words; i += 2) {
		const lo = unshuffle32(s[i]);
		const hi = unshuffle32(s[i + 1]);
		s[i] = lo & 65535 | hi << 16;
		s[i + 1] = lo >>> 16 | hi & 0xffff0000;
	}
}
function fromBI(s, words) {
	for (let i = 0; i < words; i += 2) {
		const ev = s[i];
		const od = s[i + 1];
		s[i] = shuffle32(ev & 65535 | od << 16);
		s[i + 1] = shuffle32(ev >>> 16 | od & 0xffff0000);
	}
}
function flipLC(s) {
	s[2] = ~s[2];
	s[3] = ~s[3];
	s[14] = ~s[14];
	s[15] = ~s[15];
	s[16] = ~s[16];
	s[17] = ~s[17];
	s[28] = ~s[28];
	s[29] = ~s[29];
	s[34] = ~s[34];
	s[35] = ~s[35];
	s[44] = ~s[44];
	s[45] = ~s[45];
}
function wipeScratch() {
	for (let i = 0; i < 50; i++) SHA3_SCRATCH[i] = 0;
}
function keccakP1600(s, rounds) {
	toBI(s, 50);
	flipLC(s);
	keccakP1600BI(s, rounds);
	flipLC(s);
	fromBI(s, 50);
	wipeScratch();
}
const checkRounds = (rounds) => {
	anumber(rounds, "rounds");
	if (rounds < 1 || rounds > 24) throw new Error("\"rounds\" expected integer 1..24");
};
/**
* `keccakf1600` internal permutation, additionally allows adjusting the round count.
* @param s - 5x5 Keccak state encoded as 25 lanes split into 50 uint32 words
*   in this file's local little-endian lane-word order
* @param rounds - number of rounds to execute
* @throws On wrong argument types. {@link TypeError}
* @throws On wrong argument ranges or values. {@link RangeError}
* @throws If `rounds` is outside the supported `1..24` range. {@link Error}
* @example
* Permute a Keccak state with the default 24 rounds.
* ```ts
* keccakP(new Uint32Array(50));
* ```
*/
function keccakP(s, rounds = 24) {
	if (!(s instanceof Uint32Array)) throw new TypeError("\"s\" expected Uint32Array(50), got type=" + typeof s);
	if (s.length !== 50) throw new RangeError("\"s\" expected Uint32Array(50), got length=" + s.length);
	checkRounds(rounds);
	keccakP1600(_i32(s), rounds);
}

// node_modules/@noble/post-quantum/utils.js
/**
* Utilities for hex, bytearray and number handling.
* @module
*/
/*! noble-post-quantum - MIT License (c) 2024 Paul Miller (paulmillr.com) */
/**
* Asserts that a value is a byte array and optionally checks its length.
* Returns the original reference unchanged on success, and currently also accepts Node `Buffer`
* values through the upstream validator.
* This helper throws on malformed input, so APIs that must return `false` need to guard lengths
* before decoding or before calling it.
* @example
* Validate that a value is a byte array with the expected length.
* ```ts
* abytes(new Uint8Array([1]), 1);
* ```
*/
const abytesDoc = abytes;
/**
* Returns cryptographically secure random bytes.
* Requires `globalThis.crypto.getRandomValues` and throws if that API is unavailable.
* `bytesLength` is validated by the upstream helper as a non-negative integer before allocation,
* so negative and fractional values both throw instead of truncating through JS `ToIndex`.
* @param bytesLength - Number of random bytes to generate.
* @returns Fresh random bytes.
* @example
* Generate a fresh random seed.
* ```ts
* const seed = randomBytes(4);
* ```
*/
const randomBytes = randomBytes$1;
function aobject(value, title = "object") {
	if (value === null || typeof value !== "object" || Array.isArray(value) || Object.prototype.toString.call(value) !== "[object Object]") throw new TypeError(title === "object" ? "expected valid options object" : `"${title}" expected object, got type=${typeof value}`);
	return value;
}
/**
* Compares two byte arrays in a length-constant way for equal lengths.
* Inputs are validated as byte arrays; unequal lengths return `false` immediately.
* @param a - First byte array.
* @param b - Second byte array.
* @returns Whether both arrays contain the same bytes.
* @example
* Compare two byte arrays for equality.
* ```ts
* equalBytes(new Uint8Array([1]), new Uint8Array([1]));
* ```
*/
function equalBytes(a, b) {
	a = abytes(a);
	b = abytes(b);
	if (a.length !== b.length) return false;
	let diff = 0;
	for (let i = 0; i < a.length; i++) diff |= a[i] ^ b[i];
	return diff === 0;
}
/**
* Copies bytes into a fresh `Uint8Array`.
* Returns a detached plain `Uint8Array` after validating that the input is real bytes.
* @param bytes - Source bytes.
* @returns Copy of the input bytes.
* @example
* Copy bytes into a fresh array.
* ```ts
* copyBytes(new Uint8Array([1, 2]));
* ```
*/
function copyBytes(bytes) {
	return new Uint8Array(abytes(bytes));
}
/**
* Validates that an options bag is an object.
* Any non-null, non-array object that is not an ArrayBuffer view is accepted, whatever its
* prototype: class instances, null-prototype records and objects from other realms all work.
* Individual option keys are read with own-property semantics by {@link checkOptKeys}.
* @param opts - Options object to validate.
* @throws On wrong argument types. {@link TypeError}
* @example
* Validate that an options bag is an object.
* ```ts
* validateOpts({});
* ```
*/
function validateOpts(opts) {
	if (isBytes(opts)) throw new TypeError("\"opts\" expected object, got Uint8Array");
	if (ArrayBuffer.isView(opts)) throw new TypeError("\"opts\" expected object, got ArrayBuffer view");
	aobject(opts, "opts");
}
const hasOwn = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
/**
* Reads one known option with own-property semantics. Own data properties and own getters are
* used; a key inherited from this realm's `Object.prototype` is prototype pollution and is
* treated as absent; a key inherited from any other prototype (e.g. `Object.create(defaults)` or
* a class getter) is rejected so it is never silently consumed.
*/
function getOwnOption(opts, key) {
	if (hasOwn(opts, key)) return opts[key];
	if (!(key in opts)) return void 0;
	for (let p = Object.getPrototypeOf(opts); p !== null; p = Object.getPrototypeOf(p)) {
		if (!hasOwn(p, key)) continue;
		if (p === Object.prototype) return void 0;
		throw new TypeError(`"${key}" option must be an own property`);
	}
}
/** Keys accepted by `verify`. */
const VER_OPT_KEYS = /* @__PURE__ */ Object.freeze(["context"]);
/** Keys accepted by `sign`. */
const SIG_OPT_KEYS = /* @__PURE__ */ Object.freeze(["context", "extraEntropy"]);
/**
* Rejects option keys the caller did not mean to set.
*
* Validating the types of known keys while ignoring unknown ones makes a typo
* indistinguishable from an omission, and for these options an omission is a
* security downgrade rather than a no-op: `{ ctx }` instead of `{ context }` signs
* with no domain separation, succeeds, and verifies for anyone who also supplies
* none. Nothing at any layer reports it. TypeScript catches this through excess
* property checks, so the exposure is JavaScript callers specifically.
*
* @param opts - Options object to check.
* @param allowed - The keys this call site accepts.
* Returns a frozen null-prototype snapshot built from own-property reads of the allowed keys, so
* later reads cannot fall through to a polluted prototype. Keys inherited from `Object.prototype`
* are ignored; known keys inherited from any other prototype throw.
* @throws If an unknown enumerable own key is present, or a known key is inherited from a
* prototype other than `Object.prototype`. {@link TypeError}
* @returns Sanitized snapshot of the known options.
* @example
* Accept a known option key. A key the list does not name, such as `ctx`, throws instead.
* ```ts
* import { checkOptKeys } from '@noble/post-quantum/utils.js';
* checkOptKeys({ context: new Uint8Array() }, ['context']);
* ```
*/
function checkOptKeys(opts, allowed) {
	validateOpts(opts);
	for (const k of Object.keys(opts)) {
		if (allowed.includes(k)) continue;
		if (opts[k] === void 0) continue;
		throw new TypeError("unexpected option \"" + String(k) + "\"; expected one of: " + allowed.join(", "));
	}
	const normalized = Object.create(null);
	for (const k of allowed) {
		const v = getOwnOption(opts, k);
		if (v !== void 0) normalized[k] = v;
	}
	return Object.freeze(normalized);
}
/**
* Validates common verification options.
* `context` itself is validated with `abytes(...)`, and individual algorithms may narrow support
* further after this shared options-object gate.
* @param opts - Verification options. See {@link VerOpts}.
* @param allowed - Keys this call site accepts. Defaults to {@link VER_OPT_KEYS}; surfaces that
* take extra keys, or take fewer, pass their own list.
* @throws On wrong argument types. {@link TypeError}
* @returns Frozen null-prototype snapshot of the validated options.
* @example
* Validate common verification options.
* ```ts
* validateVerOpts({ context: new Uint8Array([1]) });
* ```
*/
function validateVerOpts(opts, allowed = VER_OPT_KEYS) {
	const normalized = checkOptKeys(opts, allowed);
	if (normalized.context !== void 0) abytes(normalized.context, void 0, "opts.context");
	return normalized;
}
/**
* Validates common signing options.
* `extraEntropy` is validated with `abytes(...)`; exact lengths and extra algorithm-specific
* restrictions are enforced later by callers.
* @param opts - Signing options. See {@link SigOpts}.
* @param allowed - Keys this call site accepts. Defaults to {@link SIG_OPT_KEYS}; surfaces that
* take extra keys, or take fewer, pass their own list.
* @throws On wrong argument types. {@link TypeError}
* @returns Frozen null-prototype snapshot of the validated options.
* @example
* Validate common signing options.
* ```ts
* validateSigOpts({ extraEntropy: new Uint8Array([1]) });
* ```
*/
function validateSigOpts(opts, allowed = SIG_OPT_KEYS) {
	const normalized = checkOptKeys(opts, allowed);
	if (normalized.context !== void 0) abytes(normalized.context, void 0, "opts.context");
	if (normalized.extraEntropy !== false && normalized.extraEntropy !== void 0) abytes(normalized.extraEntropy, void 0, "opts.extraEntropy");
	return normalized;
}
/**
* Overwrites supported typed-array inputs with zeroes in place.
* Accepts direct typed arrays and one-level arrays of them.
* @param list - Typed arrays or one-level lists of typed arrays to clear.
* @example
* Overwrite typed arrays with zeroes.
* ```ts
* const buf = Uint8Array.of(1, 2, 3);
* cleanBytes(buf);
* ```
*/
function cleanBytes(...list) {
	for (const t of list) if (Array.isArray(t)) for (const b of t) b.fill(0);
	else t.fill(0);
}
/** Shared empty byte array used as the default context. */
const EMPTY = /* @__PURE__ */ Uint8Array.of();
/**
* Builds the domain-separated message payload for the pure sign/verify paths.
* Context length `255` is valid; only `ctx.length > 255` is rejected.
* @param msg - Message bytes.
* @param ctx - Optional context bytes.
* @returns Domain-separated message payload.
* @throws On wrong argument ranges or values. {@link RangeError}
* @example
* Build the domain-separated payload before direct signing.
* ```ts
* const payload = getMessage(new Uint8Array([1, 2]));
* ```
*/
function getMessage(msg, ctx = EMPTY) {
	abytes(msg, void 0, "msg");
	abytes(ctx, void 0, "ctx");
	if (ctx.length > 255) throw new RangeError("context should be 255 bytes or less");
	return concatBytes(new Uint8Array([0, ctx.length]), ctx, msg);
}
const oidNistP = /* @__PURE__ */ Uint8Array.from([
	6,
	9,
	96,
	134,
	72,
	1,
	101,
	3,
	4,
	2
]);
/**
* Output length, in bytes, that each XOF OID under this arc denotes.
*
* Unlike a fixed hash, an XOF's OID is a promise about the digest length: RFC 8702
* defines id-shake128 as SHAKE128 with 256-bit output and id-shake256 as SHAKE256 with
* 512-bit output, and FIPS 204 / FIPS 205 use exactly those pairings for pre-hash. Both
* bare noble-hashes defaults are half these values, so neither can be signed under its
* own OID.
*/
const XOF_OID_OUTPUT_LEN = /* @__PURE__ */ (() => ({
	"060960864801650304020b": 32,
	"060960864801650304020c": 64
}))();
/**
* Validates that a hash exposes a NIST hash OID and enough collision resistance.
* Current accepted surface is broader than the FIPS algorithm tables: any hash/XOF under the NIST
* `2.16.840.1.101.3.4.2.*` subtree is accepted if its effective `outputLen` is strong enough.
* XOF callers must pass a callable whose `outputLen` matches the digest length they actually intend
* to sign; bare `shake128` / `shake256` defaults are too short for the stronger prehash modes.
* @param hash - Hash function to validate.
* @param requiredStrength - Minimum required collision-resistance strength in bits.
* @throws If the hash metadata or collision resistance is insufficient. {@link Error}
* @example
* Validate that a hash exposes a NIST hash OID and enough collision resistance.
* ```ts
* import { sha256 } from '@noble/hashes/sha2.js';
* import { checkHash } from '@noble/post-quantum/utils.js';
* checkHash(sha256, 128);
* ```
*/
function checkHash(hash, requiredStrength = 0) {
	if (typeof hash !== "function" || typeof hash.create !== "function") throw new TypeError("\"hash\" expected hash function, got type=" + typeof hash);
	ahash(hash);
	anumber(requiredStrength, "requiredStrength");
	const oid = hash.oid;
	abytes(oid, void 0, "hash.oid");
	if (!equalBytes(oid.subarray(0, 10), oidNistP)) throw new Error("\"hash.oid\" is invalid: expected NIST hash");
	const xofLen = XOF_OID_OUTPUT_LEN[bytesToHex(oid)];
	if (xofLen !== void 0 && hash.outputLen !== xofLen) throw new Error("Pre-hash XOF output length must be " + xofLen + " bytes for this OID, got: " + hash.outputLen);
	const collisionResistance = hash.outputLen * 8 / 2;
	if (requiredStrength > collisionResistance) throw new Error("Pre-hash security strength too low: " + collisionResistance + ", required: " + requiredStrength);
}
/**
* Builds the domain-separated prehash payload for the prehash sign/verify paths.
* Validates the hash descriptor and requires the digest to match its declared output length.
* Context length `255` is valid; only `ctx.length > 255` is rejected.
* @param hash - Prehash function.
* @param msg - Message bytes.
* @param ctx - Optional context bytes.
* @returns Domain-separated prehash payload.
* @throws If the hash returns a value other than a byte array. {@link TypeError}
* @throws On wrong argument ranges or values. {@link RangeError}
* @example
* Build the domain-separated prehash payload for external hashing.
* ```ts
* import { sha256 } from '@noble/hashes/sha2.js';
* import { getMessagePrehash } from '@noble/post-quantum/utils.js';
* getMessagePrehash(sha256, new Uint8Array([1, 2]));
* ```
*/
function getMessagePrehash(hash, msg, ctx = EMPTY) {
	checkHash(hash);
	abytes(msg, void 0, "msg");
	abytes(ctx, void 0, "ctx");
	if (ctx.length > 255) throw new RangeError("context should be 255 bytes or less");
	const { outputLen, oid } = hash;
	const hashed = abytes(hash(msg), outputLen, "hash(msg)");
	return concatBytes(new Uint8Array([1, ctx.length]), ctx, oid, hashed);
}

// node_modules/@noble/post-quantum/ml-dsa.js
/**
* ML-DSA: Module Lattice-based Digital Signature Algorithm from
* [FIPS-204](https://csrc.nist.gov/pubs/fips/204/ipd). A.k.a. CRYSTALS-Dilithium.
*
* Has similar internals to ML-KEM, but their keys and params are different.
* Check out [official site](https://www.pq-crystals.org/dilithium/index.shtml),
* [repo](https://github.com/pq-crystals/dilithium).
* @module
*/
/*! noble-post-quantum - MIT License (c) 2024 Paul Miller (paulmillr.com) */
/**
* Keys each internal surface accepts.
*
* `context` is deliberately absent from both. The internal functions never read it: the
* public wrappers consume it when they format `M'` and must not pass it down, because a
* key that is accepted and then not acted on is the same silent downgrade this validation
* exists to prevent. `externalMu` is the mirror case, existing here and rejected above.
* `extraEntropy` is signing-only, so verification does not take it either.
*/
const INTERNAL_SIG_OPT_KEYS = /* @__PURE__ */ Object.freeze(["extraEntropy", "externalMu"]);
const INTERNAL_VER_OPT_KEYS = /* @__PURE__ */ Object.freeze(["externalMu"]);
function validateInternalOpts(opts, allowed) {
	const normalized = checkOptKeys(opts, allowed);
	if (normalized.externalMu !== void 0) abool(normalized.externalMu, "opts.externalMu");
	return normalized;
}
const N = 256;
const Q = 8380417;
const Q_HALF = 4190208;
const ROOT_OF_UNITY = 1753;
const F = 8347681;
const F_S = -32736;
const D = 13;
const T0_BIAS = 4096;
const GAMMA1_17 = 131072;
const GAMMA1_19 = 524288;
const GAMMA2_1 = Math.floor(95232) | 0;
const GAMMA2_2 = Math.floor(261888) | 0;
/** Internal params for different versions of ML-DSA  */
/** Built-in ML-DSA parameter presets keyed by security categories `2/3/5`
* for `ml_dsa44` / `ml_dsa65` / `ml_dsa87`.
* This is only the Table 1 subset used directly here: `BETA = TAU * ETA` is derived later,
* while `C_TILDE_BYTES`, `TR_BYTES`, `CRH_BYTES`, and `securityLevel` live in the preset wrappers.
*/
const PARAMS = /* @__PURE__ */ (() => Object.freeze({
	2: Object.freeze({
		K: 4,
		L: 4,
		D,
		GAMMA1: 2 ** 17,
		GAMMA2: GAMMA2_1,
		TAU: 39,
		ETA: 2,
		OMEGA: 80
	}),
	3: Object.freeze({
		K: 6,
		L: 5,
		D,
		GAMMA1: 2 ** 19,
		GAMMA2: GAMMA2_2,
		TAU: 49,
		ETA: 4,
		OMEGA: 55
	}),
	5: Object.freeze({
		K: 8,
		L: 7,
		D,
		GAMMA1: 2 ** 19,
		GAMMA2: GAMMA2_2,
		TAU: 60,
		ETA: 2,
		OMEGA: 75
	})
}))();
const NTT_TABLES = /* @__PURE__ */ (() => {
	const pows = new Int32Array(N);
	pows[0] = 1;
	for (let i = 1; i < N; i++) pows[i] = pows[i - 1] * ROOT_OF_UNITY % Q;
	const zetasS = new Int32Array(N);
	const zetasF = new Float64Array(N);
	for (let i = 0; i < N; i++) {
		let brv = 0;
		for (let b = 0, x = i; b < 8; b++, x >>= 1) brv = brv << 1 | x & 1;
		const z = pows[brv];
		const zs = z > Q_HALF ? z - Q : z;
		zetasS[i] = zs;
		zetasF[i] = zs / Q;
	}
	const z1fRaw = pows[128] * F % Q;
	const z1fS = z1fRaw > Q_HALF ? z1fRaw - Q : z1fRaw;
	return {
		zetasS,
		zetasF,
		z1fS,
		z1fF: z1fS / Q,
		invQ: 1 / Q,
		fF: F_S / Q
	};
})();
function nttForward(a, off) {
	const { zetasS, zetasF } = NTT_TABLES;
	let k = 0;
	for (let len = 128; len >= 2; len >>= 2) {
		const half = len >> 1, step = len << 1;
		for (let start = 0; start < N; start += step) {
			const z0 = zetasS[++k], z0F = zetasF[k], k1 = k << 1;
			const z1 = zetasS[k1], z1F = zetasF[k1], z2 = zetasS[k1 + 1], z2F = zetasF[k1 + 1];
			for (let j = off + start, end = off + start + half; j < end; j++) {
				const j1 = j + half, j2 = j + len, j3 = j2 + half;
				const x0 = a[j], x1 = a[j1], x2 = a[j2], x3 = a[j3];
				const t2 = Math.imul(x2, z0) - Math.imul(x2 * z0F | 0, Q) | 0;
				const t3 = Math.imul(x3, z0) - Math.imul(x3 * z0F | 0, Q) | 0;
				const y0 = x0 + t2 | 0, y2 = x0 - t2 | 0, y1 = x1 + t3 | 0, y3 = x1 - t3 | 0;
				const u1 = Math.imul(y1, z1) - Math.imul(y1 * z1F | 0, Q) | 0;
				const u3 = Math.imul(y3, z2) - Math.imul(y3 * z2F | 0, Q) | 0;
				a[j] = y0 + u1 | 0;
				a[j1] = y0 - u1 | 0;
				a[j2] = y2 + u3 | 0;
				a[j3] = y2 - u3 | 0;
			}
		}
		k += N / len;
	}
}
function nttInverse(a, off) {
	const { zetasS, zetasF, z1fS, z1fF, fF } = NTT_TABLES;
	for (let len = 1; len < 64; len <<= 2) {
		const dbl = len << 1, step = len << 2;
		for (let start = 0, kp = 128 / len - 1; start < N; start += step, kp--) {
			const kR = kp << 1, kL = kR + 1;
			const zL = zetasS[kL], zLF = zetasF[kL], zR = zetasS[kR], zRF = zetasF[kR];
			const zP = zetasS[kp], zPF = zetasF[kp];
			for (let j = off + start, end = off + start + len; j < end; j++) {
				const j1 = j + len, j2 = j + dbl, j3 = j2 + len;
				const x0 = a[j], x1 = a[j1], x2 = a[j2], x3 = a[j3];
				const y0 = x0 + x1 | 0, d0 = x1 - x0 | 0;
				const y1 = Math.imul(d0, zL) - Math.imul(d0 * zLF | 0, Q) | 0;
				const y2 = x2 + x3 | 0, d1 = x3 - x2 | 0;
				const y3 = Math.imul(d1, zR) - Math.imul(d1 * zRF | 0, Q) | 0;
				a[j] = y0 + y2 | 0;
				const d2 = y2 - y0 | 0;
				a[j2] = Math.imul(d2, zP) - Math.imul(d2 * zPF | 0, Q) | 0;
				a[j1] = y1 + y3 | 0;
				const d3 = y3 - y1 | 0;
				a[j3] = Math.imul(d3, zP) - Math.imul(d3 * zPF | 0, Q) | 0;
			}
		}
	}
	const zL = zetasS[3], zLF = zetasF[3], zR = zetasS[2], zRF = zetasF[2];
	for (let j = off, end = off + 64; j < end; j++) {
		const j1 = j + 64, j2 = j + 128, j3 = j + 192;
		const x0 = a[j], x1 = a[j1], x2 = a[j2], x3 = a[j3];
		const y0 = x0 + x1 | 0, d0 = x1 - x0 | 0;
		const y1 = Math.imul(d0, zL) - Math.imul(d0 * zLF | 0, Q) | 0;
		const y2 = x2 + x3 | 0, d1 = x3 - x2 | 0;
		const y3 = Math.imul(d1, zR) - Math.imul(d1 * zRF | 0, Q) | 0;
		const s0 = y0 + y2 | 0, d2 = y2 - y0 | 0;
		a[j] = Math.imul(s0, F_S) - Math.imul(s0 * fF | 0, Q) | 0;
		a[j2] = Math.imul(d2, z1fS) - Math.imul(d2 * z1fF | 0, Q) | 0;
		const s1 = y1 + y3 | 0, d3 = y3 - y1 | 0;
		a[j1] = Math.imul(s1, F_S) - Math.imul(s1 * fF | 0, Q) | 0;
		a[j3] = Math.imul(d3, z1fS) - Math.imul(d3 * z1fF | 0, Q) | 0;
	}
}
function mulNTTInto(dst, a, aOff, b) {
	const { invQ } = NTT_TABLES;
	for (let i = 0; i < N; i++) {
		const ai = a[aOff + i];
		const bi = b[i];
		const q = ai * bi * invQ | 0;
		dst[i] = Math.imul(ai, bi) - Math.imul(q, Q) | 0;
	}
}
function polyChknormCentered(p, off, B) {
	let bad = 0;
	for (let i = off; i < off + N; i++) {
		const v = p[i];
		const m = v >> 31;
		const abs = (v ^ m) - m;
		bad |= B - 1 - abs >> 31;
	}
	return bad !== 0;
}
function polyCenter(p) {
	for (let c = 0; c < N; c++) {
		let t = p[c];
		t = t + (t >> 31 & Q) | 0;
		p[c] = t - (Q_HALF - t >> 31 & Q) | 0;
	}
}
function power2RoundInto(t1, t0, t, s2, s2Off) {
	for (let c = 0; c < N; c++) {
		let v = t[c] + s2[s2Off + c] | 0;
		v = v + (v >> 31 & Q) | 0;
		v = v + (v >> 31 & Q) | 0;
		v = v - (8380416 - v >> 31 & Q) | 0;
		const r1 = v + 4095 >> D;
		t1[c] = r1;
		t0[c] = v - (r1 << D);
	}
}
function packT1(out, outOff, p) {
	for (let i = 0; i < 64; i++) {
		const j = i << 2, o = outOff + i * 5;
		const t0 = p[j], t1 = p[j + 1], t2 = p[j + 2], t3 = p[j + 3];
		out[o] = t0;
		out[o + 1] = t0 >> 8 | t1 << 2;
		out[o + 2] = t1 >> 6 | t2 << 4;
		out[o + 3] = t2 >> 4 | t3 << 6;
		out[o + 4] = t3 >> 2;
	}
}
function unpackT1(out, src, srcOff) {
	for (let i = 0; i < 64; i++) {
		const j = i << 2, o = srcOff + i * 5;
		const b0 = src[o], b1 = src[o + 1], b2 = src[o + 2], b3 = src[o + 3], b4 = src[o + 4];
		out[j] = b0 | (b1 & 3) << 8;
		out[j + 1] = b1 >> 2 | (b2 & 15) << 6;
		out[j + 2] = b2 >> 4 | (b3 & 63) << 4;
		out[j + 3] = b3 >> 6 | b4 << 2;
	}
}
function packT0(out, outOff, p) {
	for (let i = 0; i < 32; i++) {
		const j = i << 3, o = outOff + i * 13;
		const t0 = T0_BIAS - p[j], t1 = T0_BIAS - p[j + 1], t2 = T0_BIAS - p[j + 2], t3 = T0_BIAS - p[j + 3], t4 = T0_BIAS - p[j + 4], t5 = T0_BIAS - p[j + 5], t6 = T0_BIAS - p[j + 6], t7 = T0_BIAS - p[j + 7];
		out[o] = t0;
		out[o + 1] = t0 >> 8 | t1 << 5;
		out[o + 2] = t1 >> 3;
		out[o + 3] = t1 >> 11 | t2 << 2;
		out[o + 4] = t2 >> 6 | t3 << 7;
		out[o + 5] = t3 >> 1;
		out[o + 6] = t3 >> 9 | t4 << 4;
		out[o + 7] = t4 >> 4;
		out[o + 8] = t4 >> 12 | t5 << 1;
		out[o + 9] = t5 >> 7 | t6 << 6;
		out[o + 10] = t6 >> 2;
		out[o + 11] = t6 >> 10 | t7 << 3;
		out[o + 12] = t7 >> 5;
	}
}
function unpackT0(out, outOff, src, srcOff) {
	for (let i = 0; i < 32; i++) {
		const j = outOff + (i << 3), o = srcOff + i * 13;
		const b0 = src[o], b1 = src[o + 1], b2 = src[o + 2], b3 = src[o + 3], b4 = src[o + 4], b5 = src[o + 5], b6 = src[o + 6], b7 = src[o + 7], b8 = src[o + 8], b9 = src[o + 9], b10 = src[o + 10], b11 = src[o + 11], b12 = src[o + 12];
		out[j] = T0_BIAS - (b0 | (b1 & 31) << 8);
		out[j + 1] = T0_BIAS - (b1 >> 5 | b2 << 3 | (b3 & 3) << 11);
		out[j + 2] = T0_BIAS - (b3 >> 2 | (b4 & 127) << 6);
		out[j + 3] = T0_BIAS - (b4 >> 7 | b5 << 1 | (b6 & 15) << 9);
		out[j + 4] = T0_BIAS - (b6 >> 4 | b7 << 4 | (b8 & 1) << 12);
		out[j + 5] = T0_BIAS - (b8 >> 1 | (b9 & 63) << 7);
		out[j + 6] = T0_BIAS - (b9 >> 6 | b10 << 2 | (b11 & 7) << 10);
		out[j + 7] = T0_BIAS - (b11 >> 3 | b12 << 5);
	}
}
function packEta2(out, outOff, p, pOff) {
	for (let i = 0; i < 32; i++) {
		const j = pOff + (i << 3), o = outOff + i * 3;
		const t0 = 2 - p[j], t1 = 2 - p[j + 1], t2 = 2 - p[j + 2], t3 = 2 - p[j + 3], t4 = 2 - p[j + 4], t5 = 2 - p[j + 5], t6 = 2 - p[j + 6], t7 = 2 - p[j + 7];
		out[o] = t0 | t1 << 3 | t2 << 6;
		out[o + 1] = t2 >> 2 | t3 << 1 | t4 << 4 | t5 << 7;
		out[o + 2] = t5 >> 1 | t6 << 2 | t7 << 5;
	}
}
function unpackEta2(out, outOff, src, srcOff) {
	for (let i = 0; i < 32; i++) {
		const j = outOff + (i << 3), o = srcOff + i * 3;
		const b0 = src[o], b1 = src[o + 1], b2 = src[o + 2];
		const t0 = b0 & 7, t1 = b0 >> 3 & 7, t2 = b0 >> 6 | (b1 & 1) << 2, t3 = b1 >> 1 & 7, t4 = b1 >> 4 & 7, t5 = b1 >> 7 | (b2 & 3) << 1, t6 = b2 >> 2 & 7, t7 = b2 >> 5;
		if ((t0 | t1 | t2 | t3 | t4 | t5 | t6 | t7) > 4 && (t0 > 4 || t1 > 4 || t2 > 4 || t3 > 4 || t4 > 4 || t5 > 4 || t6 > 4 || t7 > 4)) throw new Error("malformed key s1/s2 outside of ETA range [-2, 2]");
		out[j] = 2 - t0;
		out[j + 1] = 2 - t1;
		out[j + 2] = 2 - t2;
		out[j + 3] = 2 - t3;
		out[j + 4] = 2 - t4;
		out[j + 5] = 2 - t5;
		out[j + 6] = 2 - t6;
		out[j + 7] = 2 - t7;
	}
}
function packEta4(out, outOff, p, pOff) {
	for (let i = 0; i < 128; i++) {
		const j = pOff + (i << 1), o = outOff + i;
		out[o] = 4 - p[j] | 4 - p[j + 1] << 4;
	}
}
function unpackEta4(out, outOff, src, srcOff) {
	for (let i = 0; i < 128; i++) {
		const j = outOff + (i << 1);
		const b0 = src[srcOff + i];
		const t0 = b0 & 15, t1 = b0 >> 4;
		if (t0 > 8 || t1 > 8) throw new Error("malformed key s1/s2 outside of ETA range [-4, 4]");
		out[j] = 4 - t0;
		out[j + 1] = 4 - t1;
	}
}
function packZ18(out, outOff, p, pOff) {
	for (let i = 0; i < 64; i++) {
		const j = pOff + (i << 2), o = outOff + i * 9;
		const t0 = GAMMA1_17 - p[j], t1 = GAMMA1_17 - p[j + 1], t2 = GAMMA1_17 - p[j + 2], t3 = GAMMA1_17 - p[j + 3];
		out[o] = t0;
		out[o + 1] = t0 >> 8;
		out[o + 2] = t0 >> 16 | t1 << 2;
		out[o + 3] = t1 >> 6;
		out[o + 4] = t1 >> 14 | t2 << 4;
		out[o + 5] = t2 >> 4;
		out[o + 6] = t2 >> 12 | t3 << 6;
		out[o + 7] = t3 >> 2;
		out[o + 8] = t3 >> 10;
	}
}
function unpackZ18(out, outOff, src, srcOff) {
	for (let i = 0; i < 64; i++) {
		const j = outOff + (i << 2), o = srcOff + i * 9;
		const b0 = src[o], b1 = src[o + 1], b2 = src[o + 2], b3 = src[o + 3], b4 = src[o + 4], b5 = src[o + 5], b6 = src[o + 6], b7 = src[o + 7], b8 = src[o + 8];
		out[j] = GAMMA1_17 - (b0 | b1 << 8 | (b2 & 3) << 16);
		out[j + 1] = GAMMA1_17 - (b2 >> 2 | b3 << 6 | (b4 & 15) << 14);
		out[j + 2] = GAMMA1_17 - (b4 >> 4 | b5 << 4 | (b6 & 63) << 12);
		out[j + 3] = GAMMA1_17 - (b6 >> 6 | b7 << 2 | b8 << 10);
	}
}
function packZ20(out, outOff, p, pOff) {
	for (let i = 0; i < 128; i++) {
		const j = pOff + (i << 1), o = outOff + i * 5;
		const t0 = GAMMA1_19 - p[j], t1 = GAMMA1_19 - p[j + 1];
		out[o] = t0;
		out[o + 1] = t0 >> 8;
		out[o + 2] = t0 >> 16 | t1 << 4;
		out[o + 3] = t1 >> 4;
		out[o + 4] = t1 >> 12;
	}
}
function unpackZ20(out, outOff, src, srcOff) {
	for (let i = 0; i < 128; i++) {
		const j = outOff + (i << 1), o = srcOff + i * 5;
		const b0 = src[o], b1 = src[o + 1], b2 = src[o + 2], b3 = src[o + 3], b4 = src[o + 4];
		out[j] = GAMMA1_19 - (b0 | b1 << 8 | (b2 & 15) << 16);
		out[j + 1] = GAMMA1_19 - (b2 >> 4 | b3 << 4 | b4 << 12);
	}
}
function newSponge() {
	const buf = /* @__PURE__ */ new ArrayBuffer(200);
	return {
		st: new Uint8Array(buf),
		st32: new Uint32Array(buf)
	};
}
function permute(st32) {
	swap32IfBE(st32);
	keccakP(st32);
	swap32IfBE(st32);
}
function shake256Absorb(sp, in1, in2, in3) {
	const { st, st32 } = sp;
	st32.fill(0);
	let pos = 0;
	const absorb = (buf) => {
		const len = buf.length;
		let i = 0;
		if (pos === 0 && (buf.byteOffset & 3) === 0 && len >= 136) {
			const b32 = new Uint32Array(buf.buffer, buf.byteOffset, len >> 2);
			let w = 0;
			while (len - i >= 136) {
				for (let k = 0; k < 34; k++) st32[k] ^= b32[w + k];
				permute(st32);
				w += 34;
				i += 136;
			}
		}
		while (i < len) {
			st[pos++] ^= buf[i++];
			if (pos === 136) {
				permute(st32);
				pos = 0;
			}
		}
	};
	absorb(in1);
	if (in2) absorb(in2);
	if (in3) absorb(in3);
	st[pos] ^= 31;
	st[135] ^= 128;
	permute(st32);
}
function shake256Fixed(sp, in1, in2, in3, out) {
	shake256Absorb(sp, in1, in2, in3);
	const { st, st32 } = sp;
	let pos = 0;
	const len = out.length;
	while (pos < len) {
		if (pos > 0) permute(st32);
		const take = Math.min(136, len - pos);
		out.set(st.subarray(0, take), pos);
		pos += take;
	}
}
function expandPolyA(sp, rho, j, i, out, outOff) {
	const { st, st32 } = sp;
	st32.fill(0);
	st.set(rho, 0);
	st[32] = j;
	st[33] = i;
	st[34] = 31;
	st[167] = 128;
	let cnt = 0;
	while (cnt < N) {
		permute(st32);
		for (let p = 0; p < 168 && cnt < N; p += 3) {
			const t = (st[p] | st[p + 1] << 8 | st[p + 2] << 16) & 8388607;
			if (t < Q) out[outOff + cnt++] = t;
		}
	}
}
function expandPolyAMAC(sp, rho, j, i, acc, sHat, sOff) {
	const { st, st32 } = sp;
	st32.fill(0);
	st.set(rho, 0);
	st[32] = j;
	st[33] = i;
	st[34] = 31;
	st[167] = 128;
	let cnt = 0;
	while (cnt < N) {
		permute(st32);
		for (let p = 0; p < 168 && cnt < N; p += 3) {
			const t = (st[p] | st[p + 1] << 8 | st[p + 2] << 16) & 8388607;
			if (t < Q) {
				acc[cnt] += t * sHat[sOff + cnt];
				cnt++;
			}
		}
	}
}
function expandEta(sp, rhoPrime, nonce, eta, out, outOff) {
	const { st, st32 } = sp;
	st32.fill(0);
	st.set(rhoPrime, 0);
	st[64] = nonce & 255;
	st[65] = nonce >> 8 & 255;
	st[66] = 31;
	st[135] = 128;
	let cnt = 0;
	if (eta === 2) while (cnt < N) {
		permute(st32);
		for (let p = 0; p < 136 && cnt < N; p++) {
			const b = st[p];
			const t0 = b & 15;
			const t1 = b >> 4;
			if (t0 < 15) out[outOff + cnt++] = 2 - (t0 - (205 * t0 >> 10) * 5);
			if (t1 < 15 && cnt < N) out[outOff + cnt++] = 2 - (t1 - (205 * t1 >> 10) * 5);
		}
	}
	else while (cnt < N) {
		permute(st32);
		for (let p = 0; p < 136 && cnt < N; p++) {
			const b = st[p];
			const t0 = b & 15;
			const t1 = b >> 4;
			if (t0 < 9) out[outOff + cnt++] = 4 - t0;
			if (t1 < 9 && cnt < N) out[outOff + cnt++] = 4 - t1;
		}
	}
}
function sampleInBall(sp, seed, tau, out) {
	out.fill(0);
	shake256Absorb(sp, seed, null, null);
	const { st, st32 } = sp;
	let signsLo = (st[0] | st[1] << 8 | st[2] << 16 | st[3] << 24) >>> 0;
	let signsHi = (st[4] | st[5] << 8 | st[6] << 16 | st[7] << 24) >>> 0;
	let pos = 8;
	const start = N - tau;
	for (let i = start; i < N; i++) {
		let b;
		do {
			if (pos >= 136) {
				permute(st32);
				pos = 0;
			}
			b = st[pos++];
		} while (b > i);
		out[i] = out[b];
		const bit = i - start < 32 ? signsLo & 1 : signsHi & 1;
		if (i - start < 32) signsLo >>>= 1;
		else signsHi >>>= 1;
		out[b] = 1 - (bit << 1);
	}
}
function getRounding(GAMMA2) {
	const isGamma2_2 = GAMMA2 === GAMMA2_2;
	const ALPHA = 2 * GAMMA2;
	const highBitsAndPackW1 = (w, wOff, w1, w1Out, w1PackOff) => {
		if (isGamma2_2) for (let c = 0; c < N; c += 2) {
			let v0 = w[wOff + c];
			v0 = v0 + (v0 >> 31 & Q) | 0;
			v0 = v0 - (8380416 - v0 >> 31 & Q) | 0;
			w[wOff + c] = v0;
			const h0 = Math.imul(v0 + 127 >> 7, 1025) + (1 << 21) >> 22 & 15;
			w1[wOff + c] = h0;
			let v1 = w[wOff + c + 1];
			v1 = v1 + (v1 >> 31 & Q) | 0;
			v1 = v1 - (8380416 - v1 >> 31 & Q) | 0;
			w[wOff + c + 1] = v1;
			const h1 = Math.imul(v1 + 127 >> 7, 1025) + (1 << 21) >> 22 & 15;
			w1[wOff + c + 1] = h1;
			w1Out[w1PackOff++] = h0 | h1 << 4;
		}
		else for (let c = 0; c < N; c += 4) {
			let v0 = w[wOff + c];
			v0 = v0 + (v0 >> 31 & Q) | 0;
			v0 = v0 - (8380416 - v0 >> 31 & Q) | 0;
			w[wOff + c] = v0;
			let h0 = Math.imul(v0 + 127 >> 7, 11275) + (1 << 23) >> 24;
			h0 ^= 43 - h0 >> 31 & h0;
			w1[wOff + c] = h0;
			let v1 = w[wOff + c + 1];
			v1 = v1 + (v1 >> 31 & Q) | 0;
			v1 = v1 - (8380416 - v1 >> 31 & Q) | 0;
			w[wOff + c + 1] = v1;
			let h1 = Math.imul(v1 + 127 >> 7, 11275) + (1 << 23) >> 24;
			h1 ^= 43 - h1 >> 31 & h1;
			w1[wOff + c + 1] = h1;
			let v2 = w[wOff + c + 2];
			v2 = v2 + (v2 >> 31 & Q) | 0;
			v2 = v2 - (8380416 - v2 >> 31 & Q) | 0;
			w[wOff + c + 2] = v2;
			let h2 = Math.imul(v2 + 127 >> 7, 11275) + (1 << 23) >> 24;
			h2 ^= 43 - h2 >> 31 & h2;
			w1[wOff + c + 2] = h2;
			let v3 = w[wOff + c + 3];
			v3 = v3 + (v3 >> 31 & Q) | 0;
			v3 = v3 - (8380416 - v3 >> 31 & Q) | 0;
			w[wOff + c + 3] = v3;
			let h3 = Math.imul(v3 + 127 >> 7, 11275) + (1 << 23) >> 24;
			h3 ^= 43 - h3 >> 31 & h3;
			w1[wOff + c + 3] = h3;
			w1Out[w1PackOff++] = h0 | h1 << 6;
			w1Out[w1PackOff++] = h1 >> 2 | h2 << 4;
			w1Out[w1PackOff++] = h2 >> 4 | h3 << 2;
		}
	};
	const lowBitsSub = (r0All, rOff, w, cs2) => {
		if (isGamma2_2) for (let c = 0; c < N; c++) {
			let t = cs2[c];
			t = t + (t >> 31 & Q) | 0;
			t = t - (Q_HALF - t >> 31 & Q) | 0;
			let v = w[rOff + c] - t | 0;
			v = v + (v >> 31 & Q) | 0;
			v = v - (8380416 - v >> 31 & Q) | 0;
			const a1 = Math.imul(v + 127 >> 7, 1025) + (1 << 21) >> 22 & 15;
			let a0 = v - Math.imul(a1, ALPHA) | 0;
			a0 = a0 - (Q_HALF - a0 >> 31 & Q) | 0;
			r0All[rOff + c] = a0;
		}
		else for (let c = 0; c < N; c++) {
			let t = cs2[c];
			t = t + (t >> 31 & Q) | 0;
			t = t - (Q_HALF - t >> 31 & Q) | 0;
			let v = w[rOff + c] - t | 0;
			v = v + (v >> 31 & Q) | 0;
			v = v - (8380416 - v >> 31 & Q) | 0;
			let a1 = Math.imul(v + 127 >> 7, 11275) + (1 << 23) >> 24;
			a1 ^= 43 - a1 >> 31 & a1;
			let a0 = v - Math.imul(a1, ALPHA) | 0;
			a0 = a0 - (Q_HALF - a0 >> 31 & Q) | 0;
			r0All[rOff + c] = a0;
		}
	};
	const useHintAndPackW1 = (wApprox, hRow, w1Out, w1PackOff) => {
		if (isGamma2_2) for (let c = 0; c < N; c += 2) {
			let v0 = wApprox[c];
			v0 = v0 + (v0 >> 31 & Q) | 0;
			v0 = v0 - (8380416 - v0 >> 31 & Q) | 0;
			let a10 = Math.imul(v0 + 127 >> 7, 1025) + (1 << 21) >> 22 & 15;
			if (hRow[c]) {
				let a00 = v0 - Math.imul(a10, ALPHA) | 0;
				a00 = a00 - (Q_HALF - a00 >> 31 & Q) | 0;
				a10 = a00 > 0 ? a10 + 1 & 15 : a10 - 1 & 15;
			}
			let v1 = wApprox[c + 1];
			v1 = v1 + (v1 >> 31 & Q) | 0;
			v1 = v1 - (8380416 - v1 >> 31 & Q) | 0;
			let a11 = Math.imul(v1 + 127 >> 7, 1025) + (1 << 21) >> 22 & 15;
			if (hRow[c + 1]) {
				let a01 = v1 - Math.imul(a11, ALPHA) | 0;
				a01 = a01 - (Q_HALF - a01 >> 31 & Q) | 0;
				a11 = a01 > 0 ? a11 + 1 & 15 : a11 - 1 & 15;
			}
			w1Out[w1PackOff++] = a10 | a11 << 4;
		}
		else {
			const useOne = (idx) => {
				let v = wApprox[idx];
				v = v + (v >> 31 & Q) | 0;
				v = v - (8380416 - v >> 31 & Q) | 0;
				let a1 = Math.imul(v + 127 >> 7, 11275) + (1 << 23) >> 24;
				a1 ^= 43 - a1 >> 31 & a1;
				if (hRow[idx]) {
					let a0 = v - Math.imul(a1, ALPHA) | 0;
					a0 = a0 - (Q_HALF - a0 >> 31 & Q) | 0;
					a1 = a0 > 0 ? a1 === 43 ? 0 : a1 + 1 : a1 === 0 ? 43 : a1 - 1;
				}
				return a1;
			};
			for (let c = 0; c < N; c += 4) {
				const a0 = useOne(c);
				const a1 = useOne(c + 1);
				const a2 = useOne(c + 2);
				const a3 = useOne(c + 3);
				w1Out[w1PackOff++] = a0 | a1 << 6;
				w1Out[w1PackOff++] = a1 >> 2 | a2 << 4;
				w1Out[w1PackOff++] = a2 >> 4 | a3 << 2;
			}
		}
	};
	return {
		highBitsAndPackW1,
		lowBitsSub,
		useHintAndPackW1
	};
}
function getDilithium(opts_) {
	const opts = opts_;
	const { K, L, GAMMA1, GAMMA2, TAU, ETA, OMEGA } = opts;
	const { CRH_BYTES, TR_BYTES, C_TILDE_BYTES, securityLevel } = opts;
	if (![2, 4].includes(ETA)) throw new Error("Wrong ETA");
	if (![GAMMA1_17, GAMMA1_19].includes(GAMMA1)) throw new Error("Wrong GAMMA1");
	if (![GAMMA2_1, GAMMA2_2].includes(GAMMA2)) throw new Error("Wrong GAMMA2");
	const BETA = TAU * ETA;
	const isGamma2_2 = GAMMA2 === GAMMA2_2;
	const INV_Q = 1 / Q;
	const { highBitsAndPackW1, lowBitsSub, useHintAndPackW1 } = getRounding(GAMMA2);
	const ETA_POLY_BYTES = ETA === 2 ? 96 : 128;
	const Z_POLY_BYTES = GAMMA1 === GAMMA1_17 ? 576 : 640;
	const W1_POLY_BYTES = isGamma2_2 ? 128 : 192;
	const PK_LEN = 32 + K * 320;
	const SK_LEN = 64 + TR_BYTES + (L + K) * ETA_POLY_BYTES + K * 416;
	const SIG_LEN = C_TILDE_BYTES + L * Z_POLY_BYTES + OMEGA + K;
	const packEta = ETA === 2 ? packEta2 : packEta4;
	const unpackEta = ETA === 2 ? unpackEta2 : unpackEta4;
	const packZ = GAMMA1 === GAMMA1_17 ? packZ18 : packZ20;
	const unpackZ = GAMMA1 === GAMMA1_17 ? unpackZ18 : unpackZ20;
	const matRowMul = (w, wOff, A, aRow, z) => {
		const a0 = aRow;
		const a1 = aRow + 256;
		const a2 = aRow + 512;
		const a3 = aRow + 768;
		if (L === 7) {
			const a4 = aRow + 1024;
			const a5 = aRow + 1280;
			const a6 = aRow + 1536;
			for (let c = 0; c < N; c++) {
				const sum = A[a0 + c] * z[c] + A[a1 + c] * z[256 + c] + A[a2 + c] * z[512 + c] + A[a3 + c] * z[768 + c] + A[a4 + c] * z[1024 + c] + A[a5 + c] * z[1280 + c] + A[a6 + c] * z[1536 + c];
				w[wOff + c] = sum - (sum * INV_Q | 0) * Q | 0;
			}
		} else if (L === 5) {
			const a4 = aRow + 1024;
			for (let c = 0; c < N; c++) {
				const sum = A[a0 + c] * z[c] + A[a1 + c] * z[256 + c] + A[a2 + c] * z[512 + c] + A[a3 + c] * z[768 + c] + A[a4 + c] * z[1024 + c];
				w[wOff + c] = sum - (sum * INV_Q | 0) * Q | 0;
			}
		} else for (let c = 0; c < N; c++) {
			const sum = A[a0 + c] * z[c] + A[a1 + c] * z[256 + c] + A[a2 + c] * z[512 + c] + A[a3 + c] * z[768 + c];
			w[wOff + c] = sum - (sum * INV_Q | 0) * Q | 0;
		}
	};
	const expandMask = (sp, rhoPrime, kappa, maskBuf, out, outOff) => {
		const { st, st32 } = sp;
		st32.fill(0);
		st.set(rhoPrime, 0);
		st[64] = kappa & 255;
		st[65] = kappa >> 8 & 255;
		st[66] = 31;
		st[135] = 128;
		let off = 0;
		for (let b = 0; b < 4; b++) {
			permute(st32);
			maskBuf.set(st.subarray(0, 136), off);
			off += 136;
		}
		permute(st32);
		maskBuf.set(st.subarray(0, Z_POLY_BYTES - 544), off);
		unpackZ(out, outOff, maskBuf, 0);
	};
	const signRandBytes = 32;
	const internal = Object.freeze({
		info: Object.freeze({ type: "internal-ml-dsa" }),
		lengths: Object.freeze({
			secretKey: SK_LEN,
			publicKey: PK_LEN,
			seed: 32,
			signature: SIG_LEN,
			signRand: signRandBytes
		}),
		keygen: (seed) => {
			const seedDst = /* @__PURE__ */ new Uint8Array(34);
			const randSeed = seed === void 0;
			if (randSeed) seed = randomBytes(32);
			abytesDoc(seed, 32, "seed");
			seedDst.set(seed);
			if (randSeed) cleanBytes(seed);
			seedDst[32] = K;
			seedDst[33] = L;
			const sp = newSponge();
			const seedExpanded = /* @__PURE__ */ new Uint8Array(128);
			const s1 = new Int32Array(L * N);
			const s2 = new Int32Array(K * N);
			const s1Hat = new Int32Array(L * N);
			const acc = new Float64Array(N);
			const t = new Int32Array(N);
			const t0 = new Int32Array(N);
			const t1 = new Int32Array(N);
			try {
				shake256Fixed(sp, seedDst, null, null, seedExpanded);
				const rho = seedExpanded.subarray(0, 32);
				const rhoPrime = seedExpanded.subarray(32, 96);
				const K_ = seedExpanded.subarray(96, 128);
				for (let i = 0; i < L; i++) expandEta(sp, rhoPrime, i, ETA, s1, i * N);
				for (let i = 0; i < K; i++) expandEta(sp, rhoPrime, L + i, ETA, s2, i * N);
				s1Hat.set(s1);
				for (let i = 0; i < L; i++) nttForward(s1Hat, i * N);
				const publicKey = new Uint8Array(PK_LEN);
				publicKey.set(rho, 0);
				const secretKey = new Uint8Array(SK_LEN);
				secretKey.set(rho, 0);
				secretKey.set(K_, 32);
				let skOff = 64 + TR_BYTES;
				for (let i = 0; i < L; i++, skOff += ETA_POLY_BYTES) packEta(secretKey, skOff, s1, i * N);
				for (let i = 0; i < K; i++, skOff += ETA_POLY_BYTES) packEta(secretKey, skOff, s2, i * N);
				for (let i = 0, pkOff = 32; i < K; i++, pkOff += 320, skOff += 416) {
					acc.fill(0);
					for (let j = 0; j < L; j++) expandPolyAMAC(sp, rho, j, i, acc, s1Hat, j * N);
					for (let c = 0; c < N; c++) {
						const s = acc[c];
						t[c] = s - (s * INV_Q | 0) * Q | 0;
					}
					nttInverse(t, 0);
					power2RoundInto(t1, t0, t, s2, i * N);
					packT1(publicKey, pkOff, t1);
					packT0(secretKey, skOff, t0);
				}
				shake256Fixed(sp, publicKey, null, null, secretKey.subarray(64, 64 + TR_BYTES));
				return {
					publicKey,
					secretKey
				};
			} finally {
				cleanBytes(sp.st, seedDst, seedExpanded, s1, s2, s1Hat, t, t0, t1);
				acc.fill(0);
			}
		},
		getPublicKey: (secretKey) => {
			abytesDoc(secretKey, SK_LEN, "secretKey");
			const rho = secretKey.subarray(0, 32);
			const sp = newSponge();
			const s1Hat = new Int32Array(L * N);
			const s2 = new Int32Array(K * N);
			const acc = new Float64Array(N);
			const tmp = new Int32Array(N);
			const t1 = new Int32Array(N);
			try {
				let off = 64 + TR_BYTES;
				for (let i = 0; i < L; i++, off += ETA_POLY_BYTES) {
					unpackEta(s1Hat, i * N, secretKey, off);
					nttForward(s1Hat, i * N);
				}
				for (let i = 0; i < K; i++, off += ETA_POLY_BYTES) unpackEta(s2, i * N, secretKey, off);
				const publicKey = new Uint8Array(PK_LEN);
				publicKey.set(rho, 0);
				for (let i = 0, pkOff = 32; i < K; i++, pkOff += 320) {
					acc.fill(0);
					for (let j = 0; j < L; j++) expandPolyAMAC(sp, rho, j, i, acc, s1Hat, j * N);
					for (let c = 0; c < N; c++) {
						const s = acc[c];
						tmp[c] = s - (s * INV_Q | 0) * Q | 0;
					}
					nttInverse(tmp, 0);
					power2RoundInto(t1, tmp, tmp, s2, i * N);
					packT1(publicKey, pkOff, t1);
				}
				return publicKey;
			} finally {
				cleanBytes(sp.st, s1Hat, s2, tmp, t1);
				acc.fill(0);
			}
		},
		sign: (msg, secretKey, opts = {}) => {
			opts = validateSigOpts(opts, INTERNAL_SIG_OPT_KEYS);
			opts = validateInternalOpts(opts, INTERNAL_SIG_OPT_KEYS);
			const { extraEntropy: random, externalMu = false } = opts;
			if (externalMu) abytesDoc(msg, CRH_BYTES, "mu");
			else abytesDoc(msg, void 0, "msg");
			const ownRnd = random === false || random === void 0;
			const rnd = random === false ? /* @__PURE__ */ new Uint8Array(32) : random === void 0 ? randomBytes(signRandBytes) : random;
			abytesDoc(rnd, 32, "extraEntropy");
			const s1Hat = new Int32Array(L * N);
			const s2Hat = new Int32Array(K * N);
			const t0Hat = new Int32Array(K * N);
			try {
				abytesDoc(secretKey, SK_LEN, "secretKey");
				let off = 64 + TR_BYTES;
				for (let i = 0; i < L; i++, off += ETA_POLY_BYTES) {
					unpackEta(s1Hat, i * N, secretKey, off);
					nttForward(s1Hat, i * N);
				}
				for (let i = 0; i < K; i++, off += ETA_POLY_BYTES) {
					unpackEta(s2Hat, i * N, secretKey, off);
					nttForward(s2Hat, i * N);
				}
				for (let i = 0; i < K; i++, off += 416) {
					unpackT0(t0Hat, i * N, secretKey, off);
					nttForward(t0Hat, i * N);
				}
			} catch (error) {
				cleanBytes(s1Hat, s2Hat, t0Hat);
				if (ownRnd) cleanBytes(rnd);
				throw error;
			}
			const rho = secretKey.subarray(0, 32);
			const _K = secretKey.subarray(32, 64);
			const tr = secretKey.subarray(64, 64 + TR_BYTES);
			const sp = newSponge();
			const A = new Int32Array(K * L * N);
			const mu = externalMu ? msg : new Uint8Array(CRH_BYTES);
			const rhoprime = new Uint8Array(CRH_BYTES);
			const maskBuf = new Uint8Array(Z_POLY_BYTES);
			const y = new Int32Array(L * N);
			const zNtt = new Int32Array(L * N);
			const w = new Int32Array(K * N);
			const w1 = new Uint8Array(K * N);
			const cTildeIn = new Uint8Array(CRH_BYTES + K * W1_POLY_BYTES);
			const cTilde = new Uint8Array(C_TILDE_BYTES);
			const cHat = new Int32Array(N);
			const zOut = new Int32Array(L * N);
			const tmp = new Int32Array(N);
			const r0All = new Int32Array(K * N);
			const hintBuf = new Uint8Array(OMEGA + K);
			try {
				for (let i = 0; i < K; i++) for (let j = 0; j < L; j++) expandPolyA(sp, rho, j, i, A, (i * L + j) * N);
				if (!externalMu) shake256Fixed(sp, tr, msg, null, mu);
				shake256Fixed(sp, _K, rnd, mu, rhoprime);
				if (ownRnd) cleanBytes(rnd);
				cTildeIn.set(mu, 0);
				main_loop: for (let kappa = 0;;) {
					for (let i = 0; i < L; i++, kappa++) expandMask(sp, rhoprime, kappa, maskBuf, y, i * N);
					zNtt.set(y);
					for (let i = 0; i < L; i++) nttForward(zNtt, i * N);
					for (let i = 0, w1PackOff = CRH_BYTES; i < K; i++, w1PackOff += W1_POLY_BYTES) {
						const wOff = i * N;
						matRowMul(w, wOff, A, i * L * N, zNtt);
						nttInverse(w, wOff);
						highBitsAndPackW1(w, wOff, w1, cTildeIn, w1PackOff);
					}
					shake256Fixed(sp, cTildeIn, null, null, cTilde);
					sampleInBall(sp, cTilde, TAU, cHat);
					nttForward(cHat, 0);
					for (let i = 0; i < L; i++) {
						const zOff = i * N;
						mulNTTInto(tmp, s1Hat, zOff, cHat);
						nttInverse(tmp, 0);
						polyCenter(tmp);
						for (let c = 0; c < N; c++) zOut[zOff + c] = tmp[c] + y[zOff + c] | 0;
						if (polyChknormCentered(zOut, zOff, GAMMA1 - BETA)) continue main_loop;
					}
					for (let i = 0; i < K; i++) {
						const rOff = i * N;
						mulNTTInto(tmp, s2Hat, rOff, cHat);
						nttInverse(tmp, 0);
						lowBitsSub(r0All, rOff, w, tmp);
						if (polyChknormCentered(r0All, rOff, GAMMA2 - BETA)) continue main_loop;
					}
					let cnt = 0;
					hintBuf.fill(0);
					for (let i = 0; i < K; i++) {
						const hOff = i * N;
						mulNTTInto(tmp, t0Hat, hOff, cHat);
						nttInverse(tmp, 0);
						polyCenter(tmp);
						if (polyChknormCentered(tmp, 0, GAMMA2)) continue main_loop;
						for (let c = 0; c < N; c++) {
							const zSigned = r0All[hOff + c] + tmp[c] | 0;
							if (zSigned > GAMMA2 || zSigned < -GAMMA2 || zSigned === -GAMMA2 && w1[hOff + c] !== 0) {
								if (cnt >= OMEGA) continue main_loop;
								hintBuf[cnt++] = c;
							}
						}
						hintBuf[OMEGA + i] = cnt;
					}
					const res = new Uint8Array(SIG_LEN);
					res.set(cTilde, 0);
					let sigOff = C_TILDE_BYTES;
					for (let i = 0; i < L; i++, sigOff += Z_POLY_BYTES) packZ(res, sigOff, zOut, i * N);
					res.set(hintBuf, sigOff);
					return res;
				}
			} finally {
				cleanBytes(sp.st, A, s1Hat, s2Hat, t0Hat, rhoprime, maskBuf, y, zNtt, w, w1, cTildeIn, cTilde, cHat, zOut, tmp, r0All, hintBuf);
				if (ownRnd) cleanBytes(rnd);
				if (!externalMu) cleanBytes(mu);
			}
		},
		verify: (sig, msg, publicKey, opts = {}) => {
			opts = validateInternalOpts(opts, INTERNAL_VER_OPT_KEYS);
			const { externalMu = false } = opts;
			if (externalMu) abytesDoc(msg, CRH_BYTES, "mu");
			else abytesDoc(msg, void 0, "msg");
			abytesDoc(publicKey, PK_LEN, "publicKey");
			abytesDoc(sig, SIG_LEN, "signature");
			const sigCopy = copyBytes(sig);
			const cTilde = sigCopy.subarray(0, C_TILDE_BYTES);
			const hintOff = C_TILDE_BYTES + L * Z_POLY_BYTES;
			let prevK = 0;
			for (let i = 0; i < K; i++) {
				const ki = sigCopy[hintOff + OMEGA + i];
				if (ki < prevK || ki > OMEGA) return false;
				for (let j = prevK + 1; j < ki; j++) if (sigCopy[hintOff + j] <= sigCopy[hintOff + j - 1]) return false;
				prevK = ki;
			}
			for (let j = prevK; j < OMEGA; j++) if (sigCopy[hintOff + j] !== 0) return false;
			const z = new Int32Array(L * N);
			for (let i = 0; i < L; i++) {
				unpackZ(z, i * N, sigCopy, C_TILDE_BYTES + i * Z_POLY_BYTES);
				if (polyChknormCentered(z, i * N, GAMMA1 - BETA)) return false;
				nttForward(z, i * N);
			}
			const sp = newSponge();
			const rho = publicKey.subarray(0, 32);
			const tr = new Uint8Array(TR_BYTES);
			shake256Fixed(sp, publicKey, null, null, tr);
			const mu = externalMu ? msg : new Uint8Array(CRH_BYTES);
			if (!externalMu) shake256Fixed(sp, tr, msg, null, mu);
			const cHat = new Int32Array(N);
			sampleInBall(sp, cTilde, TAU, cHat);
			nttForward(cHat, 0);
			const c2In = new Uint8Array(CRH_BYTES + K * W1_POLY_BYTES);
			c2In.set(mu, 0);
			const acc = new Float64Array(N);
			const wApprox = new Int32Array(N);
			const t1Poly = new Int32Array(N);
			const hRow = new Uint8Array(N);
			for (let i = 0, hStart = 0, w1PackOff = CRH_BYTES; i < K; i++, w1PackOff += W1_POLY_BYTES) {
				unpackT1(t1Poly, publicKey, 32 + i * 320);
				for (let c = 0; c < N; c++) t1Poly[c] <<= D;
				nttForward(t1Poly, 0);
				acc.fill(0);
				for (let j = 0; j < L; j++) expandPolyAMAC(sp, rho, j, i, acc, z, j * N);
				for (let c = 0; c < N; c++) {
					const ti = t1Poly[c];
					const ci = cHat[c];
					const ct = Math.imul(ti, ci) - Math.imul(ti * ci * INV_Q | 0, Q) | 0;
					const sum = acc[c] - ct;
					wApprox[c] = sum - (sum * INV_Q | 0) * Q | 0;
				}
				nttInverse(wApprox, 0);
				const hEnd = sigCopy[hintOff + OMEGA + i];
				for (let j = hStart; j < hEnd; j++) hRow[sigCopy[hintOff + j]] = 1;
				useHintAndPackW1(wApprox, hRow, c2In, w1PackOff);
				for (let j = hStart; j < hEnd; j++) hRow[sigCopy[hintOff + j]] = 0;
				hStart = hEnd;
			}
			const c2 = new Uint8Array(C_TILDE_BYTES);
			shake256Fixed(sp, c2In, null, null, c2);
			return equalBytes(cTilde, c2);
		}
	});
	return Object.freeze({
		info: Object.freeze({ type: "ml-dsa" }),
		internal,
		securityLevel,
		keygen: internal.keygen,
		lengths: internal.lengths,
		getPublicKey: internal.getPublicKey,
		sign: (msg, secretKey, opts = {}) => {
			opts = validateSigOpts(opts);
			const M = getMessage(msg, opts.context);
			const res = internal.sign(M, secretKey, {
				extraEntropy: opts.extraEntropy,
				externalMu: false
			});
			cleanBytes(M);
			return res;
		},
		verify: (sig, msg, publicKey, opts = {}) => {
			opts = validateVerOpts(opts);
			abytesDoc(sig, void 0, "signature");
			return internal.verify(sig, getMessage(msg, opts.context), publicKey, { externalMu: false });
		},
		prehash: (hash) => {
			checkHash(hash, securityLevel);
			const rawHash = hash;
			return Object.freeze({
				info: Object.freeze({ type: "hashml-dsa" }),
				securityLevel,
				lengths: internal.lengths,
				keygen: internal.keygen,
				getPublicKey: internal.getPublicKey,
				sign: (msg, secretKey, opts = {}) => {
					opts = validateSigOpts(opts);
					const M = getMessagePrehash(rawHash, msg, opts.context);
					const res = internal.sign(M, secretKey, {
						extraEntropy: opts.extraEntropy,
						externalMu: false
					});
					cleanBytes(M);
					return res;
				},
				verify: (sig, msg, publicKey, opts = {}) => {
					opts = validateVerOpts(opts);
					abytesDoc(sig, void 0, "signature");
					return internal.verify(sig, getMessagePrehash(rawHash, msg, opts.context), publicKey, { externalMu: false });
				}
			});
		}
	});
}
/** ML-DSA-65 for 192-bit security level. Not recommended after 2030, as per ASD. */
const ml_dsa65 = /* @__PURE__ */ (() => getDilithium({
	...PARAMS[3],
	CRH_BYTES: 64,
	TR_BYTES: 64,
	C_TILDE_BYTES: 48,
	securityLevel: 192
}))();

exports.ml_dsa65 = ml_dsa65;