import { readFileSync, statSync } from "node:fs";

/** The size limit for a config document or a manifest of the project. */
export const MAX_CONFIG_DOCUMENT_BYTES = 2 * 1024 * 1024;

/**
 * `readFileSync` for a path in the project. A path that is not a regular file
 * throws, because a read of a special file can wait or can have no end. A file
 * with more than `maxBytes` bytes throws before the read.
 *
 * @param {string} file
 * @param {BufferEncoding} [encoding]
 * @param {number} [maxBytes]
 */
export const readRegularFile = (file, encoding, maxBytes = undefined) => {
  const stats = statSync(file);
  if (!stats.isFile()) throw new Error(`${file} is not a regular file`);
  if (maxBytes !== undefined && stats.size > maxBytes) {
    throw new Error(`${file} exceeds the ${maxBytes} byte read limit`);
  }
  return readFileSync(file, encoding);
};
