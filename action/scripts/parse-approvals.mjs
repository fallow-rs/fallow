#!/usr/bin/env node
// Parse scoped config-change approval lines (`<path> <key> <transition> -- <reason>`)
// into structured JSON entries for `fallow audit --approve-config-change-file`.
//
// Usage:
//   node parse-approvals.mjs --source action-input < input.txt
//   node parse-approvals.mjs --source pr-review --approver octocat --lenient < input.txt

import { readFileSync } from 'node:fs';

function splitSpecReason(line) {
  let inDoubleQuote = false;
  let escaped = false;
  let braceDepth = 0;

  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (inDoubleQuote) {
      if (escaped) {
        escaped = false;
      } else if (ch === '\\') {
        escaped = true;
      } else if (ch === '"') {
        inDoubleQuote = false;
      }
      continue;
    }
    if (ch === '"') {
      inDoubleQuote = true;
    } else if (ch === '{') {
      braceDepth += 1;
    } else if (ch === '}') {
      braceDepth = Math.max(0, braceDepth - 1);
    } else if (braceDepth === 0 && line.startsWith(' -- ', i)) {
      return {
        head: line.slice(0, i).trim(),
        reason: line.slice(i + 4).trim(),
      };
    }
  }
  return null;
}

function takePathToken(head) {
  const trimmed = head.trimStart();
  if (trimmed.startsWith('"')) {
    let out = '';
    let escaped = false;
    for (let i = 1; i < trimmed.length; i += 1) {
      const ch = trimmed[i];
      if (escaped) {
        out += ch;
        escaped = false;
        continue;
      }
      if (ch === '\\') {
        escaped = true;
        continue;
      }
      if (ch === '"') {
        const rest = trimmed.slice(i + 1);
        if (rest.length > 0 && !/^\s/.test(rest)) {
          return { error: 'expected whitespace after closing quote in path' };
        }
        return { path: out, rest: rest.trimStart() };
      }
      out += ch;
    }
    return { error: 'unterminated quoted path' };
  }
  const match = /^(\S+)\s+(.+)$/.exec(trimmed);
  if (!match) {
    return { error: 'expected `<path> <key> <transition> -- <reason>`' };
  }
  return { path: match[1], rest: match[2].trimStart() };
}

const POLICY_WITNESSED_RULES = new Set([
  'boundary-violation',
  'boundary-coverage',
  'boundary-call-violation',
  'policy-violation',
]);

function hasControlChars(value, allowTab) {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (allowTab && code === 0x09) {
      continue;
    }
    if (code < 0x20 || code === 0x7f) {
      return true;
    }
  }
  return false;
}

function parseLine(rawLine, source, approver) {
  const trimmed = rawLine.trim();
  const split = splitSpecReason(trimmed);
  if (!split) {
    return { error: `missing \` -- <reason>\` separator in \`${trimmed}\`` };
  }
  const pathResult = takePathToken(split.head);
  if (pathResult.error) {
    return { error: `${pathResult.error} in \`${trimmed}\`` };
  }
  const keyMatch = /^(\S+)\s+(.+)$/.exec(pathResult.rest);
  if (!keyMatch) {
    return { error: `expected \`<path> <key> <transition> -- <reason>\` in \`${trimmed}\`` };
  }
  const path = pathResult.path.trim();
  const key = keyMatch[1].replace(/:$/, '');
  const transition = keyMatch[2].trim();
  const reason = split.reason;
  if (!path || !key || !transition || !reason) {
    return { error: `empty path, key, transition, or reason in \`${trimmed}\`` };
  }
  if (path.includes('*') || path.includes('?')) {
    return { error: `config approval path \`${path}\` must not contain wildcards` };
  }
  if (hasControlChars(path, false)) {
    return { error: 'config approval path must not contain control characters' };
  }
  if (key.includes('*') || key.includes('?')) {
    return { error: `config approval key \`${key}\` must not contain wildcards` };
  }
  if (POLICY_WITNESSED_RULES.has(key)) {
    return {
      error: `config approval cannot waive policy-witnessed rule \`${key}\``,
    };
  }
  if (hasControlChars(reason, true)) {
    return { error: 'config approval reason must not contain control characters' };
  }
  return {
    entry: {
      path,
      key,
      transition,
      reason,
      source,
      approver: approver || null,
    },
  };
}

function main() {
  const args = process.argv.slice(2);
  let source = '';
  let approver = '';
  let lenient = false;

  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === '--source' && i + 1 < args.length) {
      source = args[i + 1];
      i += 1;
    } else if (args[i] === '--approver' && i + 1 < args.length) {
      approver = args[i + 1];
      i += 1;
    } else if (args[i] === '--lenient') {
      lenient = true;
    }
  }

  if (source !== 'action-input' && source !== 'pr-review') {
    process.stderr.write('parse-approvals: --source must be action-input or pr-review\n');
    process.exit(2);
  }

  const input = readFileSync(0, 'utf8');
  const lines = input.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');
  const entries = [];
  const errors = [];

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed) {
      continue;
    }
    if (source === 'action-input' && trimmed.startsWith('#')) {
      continue;
    }
    const result = parseLine(trimmed, source, approver);
    if (result.error) {
      if (lenient) {
        errors.push(result.error);
      } else {
        process.stderr.write(`${result.error}\n`);
        process.exit(2);
      }
    } else {
      entries.push(result.entry);
    }
  }

  for (const err of errors) {
    process.stderr.write(`warning: skipped invalid fallow-approve line: ${err}\n`);
  }
  process.stdout.write(`${JSON.stringify(entries)}\n`);
}

main();
