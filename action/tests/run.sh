#!/usr/bin/env bash
# Test suite for fallow GitHub Action scripts
# Run: bash action/tests/run.sh

set -o pipefail
# A Git hook sets these variables. The Git commands of the fixtures would then
# change the repository of the caller.
# shellcheck disable=SC2046
unset $(git rev-parse --local-env-vars)

DIR="$(cd "$(dirname "$0")" && pwd)"
FIXTURES="$DIR/fixtures"
# The scope step writes to $RUNNER_TEMP/fallow-scope. A private directory
# keeps two runs of this suite on one machine apart.
RUN_SH_RUNNER_TEMP=$(mktemp -d)
unset FALLOW_ACTION_ARTIFACTS_MANIFEST
export RUNNER_TEMP="$RUN_SH_RUNNER_TEMP"
PASSED=0
FAILED=0
ERRORS=()

# --- Helpers ---

pass() { PASSED=$((PASSED + 1)); echo "  ✓ $1"; }
fail() { FAILED=$((FAILED + 1)); ERRORS+=("$1: $2"); echo "  ✗ $1 - $2"; }

assert_contains() {
  local output="$1" expected="$2" name="$3"
  if [[ "$output" == *"$expected"* ]]; then
    pass "$name"
  else
    fail "$name" "expected to contain: $expected"
  fi
}

assert_not_contains() {
  local output="$1" unexpected="$2" name="$3"
  if [[ "$output" == *"$unexpected"* ]]; then
    fail "$name" "should NOT contain: $unexpected"
  else
    pass "$name"
  fi
}

assert_json_length() {
  local output="$1" expected="$2" name="$3"
  local actual
  actual=$(echo "$output" | jq 'length' 2>/dev/null)
  if [ "$actual" = "$expected" ]; then
    pass "$name"
  else
    fail "$name" "expected length $expected, got $actual"
  fi
}

assert_valid_json() {
  local output="$1" name="$2"
  if echo "$output" | jq -e '.' > /dev/null 2>&1; then
    pass "$name"
  else
    fail "$name" "invalid JSON output"
  fi
}

assert_valid_markdown() {
  local output="$1" name="$2"
  if [ -n "$output" ]; then
    pass "$name"
  else
    fail "$name" "empty markdown output"
  fi
}

assert_json_value() {
  local output="$1" jq_expr="$2" expected="$3" name="$4"
  local actual
  actual=$(echo "$output" | jq -r "$jq_expr" 2>/dev/null)
  if [ "$actual" = "$expected" ]; then
    pass "$name"
  else
    fail "$name" "expected $expected, got $actual"
  fi
}

assert_safe_workflow_output() {
  local output="$1" expected_lines="$2" name="$3"
  local actual_lines
  actual_lines=$(printf '%s\n' "$output" | awk 'END { print NR }')
  if [[ "$output" == *$'\r'* ]]; then
    fail "$name" "contains a raw carriage return"
  elif [ "$actual_lines" != "$expected_lines" ]; then
    fail "$name" "expected $expected_lines command lines, got $actual_lines"
  elif printf '%s\n' "$output" | grep -qv '^::'; then
    fail "$name" "contains a non-command continuation line"
  else
    pass "$name"
  fi
}

# --- Repository config hygiene ---

echo ""
echo "=== Repository config hygiene ==="

CONFIG_HYGIENE_JS=$(mktemp)
cat > "$CONFIG_HYGIENE_JS" <<'NODE'
const { readdirSync, readFileSync, statSync } = require("node:fs");
const { join } = require("node:path");

const ignored = new Set([".git", "target", "node_modules"]);
const configNames = new Set([".fallowrc.json", ".fallowrc.jsonc"]);
const issues = [];

const stripJsonc = (input) => {
  let output = "";
  let inString = false;
  let escaped = false;
  for (let i = 0; i < input.length; i += 1) {
    const char = input[i];
    const next = input[i + 1];
    if (inString) {
      output += char;
      if (escaped) {
        escaped = false;
      } else if (char === "\\") {
        escaped = true;
      } else if (char === "\"") {
        inString = false;
      }
      continue;
    }
    if (char === "\"") {
      inString = true;
      output += char;
      continue;
    }
    if (char === "/" && next === "/") {
      while (i < input.length && input[i] !== "\n") i += 1;
      output += "\n";
      continue;
    }
    if (char === "/" && next === "*") {
      i += 2;
      while (i < input.length && !(input[i] === "*" && input[i + 1] === "/")) i += 1;
      i += 1;
      output += " ";
      continue;
    }
    output += char;
  }
  return output;
};

const findDuplicateKeys = (source, path) => {
  const stripped = stripJsonc(source);
  const duplicatePattern = /"([^"\\]*(?:\\.[^"\\]*)*)"\s*:/g;
  const stack = [];
  const objectKeys = [new Set()];
  let match;
  let i = 0;
  let inString = false;
  let escaped = false;
  while (i < stripped.length) {
    const char = stripped[i];
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (char === "\\") {
        escaped = true;
      } else if (char === "\"") {
        inString = false;
      }
      i += 1;
      continue;
    }
    if (char === "\"") {
      duplicatePattern.lastIndex = i;
      match = duplicatePattern.exec(stripped);
      if (match && match.index === i) {
        const key = JSON.parse(`"${match[1]}"`);
        const current = objectKeys[objectKeys.length - 1];
        if (current.has(key)) {
          issues.push(`${path}: duplicate key ${[...stack, key].join(".")}`);
        }
        current.add(key);
        i = duplicatePattern.lastIndex;
        continue;
      }
      inString = true;
    } else if (char === "{") {
      objectKeys.push(new Set());
      stack.push("<object>");
    } else if (char === "}") {
      objectKeys.pop();
      stack.pop();
    }
    i += 1;
  }
};

const walk = (dir) => {
  for (const entry of readdirSync(dir)) {
    if (ignored.has(entry)) continue;
    const path = join(dir, entry);
    const stat = statSync(path);
    if (stat.isDirectory()) {
      walk(path);
    } else if (configNames.has(entry)) {
      findDuplicateKeys(readFileSync(path, "utf8"), path);
    }
  }
};

walk(".");
for (const issue of issues) console.log(issue);
process.exit(issues.length === 0 ? 0 : 1);
NODE
DUPLICATE_CONFIG_KEYS=$(cd "$DIR/../.." && node "$CONFIG_HYGIENE_JS")
rm -f "$CONFIG_HYGIENE_JS"
if [ -z "$DUPLICATE_CONFIG_KEYS" ]; then
  pass "repo fallow configs have no duplicate JSON keys"
else
  fail "repo fallow configs have no duplicate JSON keys" "$DUPLICATE_CONFIG_KEYS"
fi

# --- Install script tests ---

echo ""
echo "=== Install script ==="

if node --test "$DIR/trust-boundaries.test.mjs"; then
  pass "artifacts: static checkout paths and workflow messages are contained"
else
  fail "artifacts: static checkout paths and workflow messages are contained" "regression test failed"
fi

if node --test "$DIR/install-verification-timeout.test.mjs"; then
  pass "install: binary verification is supervised"
else
  fail "install: binary verification is supervised" "regression test failed"
fi

if node --test "$DIR/rebase-sarif.test.mjs"; then
  pass "sarif: nested root URIs rebase onto the repository checkout"
else
  fail "sarif: nested root URIs rebase onto the repository checkout" "regression test failed"
fi

if node --test "$DIR/cache-key.test.mjs"; then
  pass "cache: repeated steps reuse the first restore and warn on artifacts-dir inside .fallow"
else
  fail "cache: repeated steps reuse the first restore and warn on artifacts-dir inside .fallow" "regression test failed"
fi

INSTALL_TMP=$(mktemp -d)
trap 'rm -rf "$INSTALL_TMP"' EXIT
mkdir -p "$INSTALL_TMP/pinned" "$INSTALL_TMP/range" "$INSTALL_TMP/unsafe" "$INSTALL_TMP/empty"

cat > "$INSTALL_TMP/pinned/package.json" <<'JSON'
{"devDependencies":{"fallow":"2.7.3"}}
JSON
cat > "$INSTALL_TMP/range/package.json" <<'JSON'
{"dependencies":{"fallow":"^2.52.0"}}
JSON
cat > "$INSTALL_TMP/unsafe/package.json" <<'JSON'
{"devDependencies":{"fallow":"workspace:*"}}
JSON

# Print PATH without any fallow command. A folder that holds one is replaced by
# a folder of links to its other commands, because node and npm can be there too.
path_without_fallow() {
  local links="$1" entry result="" index=0
  local -a entries
  IFS=: read -ra entries <<< "$PATH"
  for entry in "${entries[@]}"; do
    if [ -e "$entry/fallow" ]; then
      index=$((index + 1))
      mkdir -p "$links/$index"
      ln -s "$(cd "$entry" && pwd)"/* "$links/$index/"
      rm "$links/$index/fallow"
      entry="$links/$index"
    fi
    result="${result:+$result:}$entry"
  done
  printf '%s' "$result"
}

# The dry run asks a fallow on PATH for the project config. An installed
# version without `config show` stops the dry run.
OUT=$(PATH="$(path_without_fallow "$INSTALL_TMP/path")" INPUT_ROOT="$INSTALL_TMP/pinned" FALLOW_VERSION="" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
assert_contains "$OUT" "fallow@^4" "install: default ignores the project version"
mkdir -p "$INSTALL_TMP/ta-jsonc"
echo '{"typeAware":{"enabled":true}}' > "$INSTALL_TMP/ta-jsonc/.fallowrc.json"
OUT=$(INPUT_ROOT="$INSTALL_TMP/empty" INPUT_TYPE_AWARE=true FALLOW_VERSION="" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
assert_contains "$OUT" "Type-aware sidecar enabled via the action 'type-aware' input" "sidecar: input true forces provisioning"
assert_contains "$OUT" "fallow-type-aware@" "sidecar: input true installs sidecar"

for command in security duplication; do
  OUT=$(INPUT_COMMAND="$command" INPUT_ROOT="$INSTALL_TMP/ta-jsonc" INPUT_TYPE_AWARE=true FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
  assert_not_contains "$OUT" "fallow-type-aware@" "sidecar: $command skips provisioning"
  out=$(INPUT_COMMAND="$command" INPUT_TYPE_AWARE_REQUIRE=complete bash "$DIR/../scripts/removed-inputs.sh" 2>&1)
  if [ "$?" = 2 ]; then
    assert_contains "$out" ".fallowrc typeAware.require" "$command rejects the removed type-aware-require input"
  else
    fail "$command rejects the removed type-aware-require input" "$out"
  fi
done

OUT=$(INPUT_ROOT="$INSTALL_TMP/ta-jsonc" INPUT_TYPE_AWARE=false FALLOW_VERSION="" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
assert_not_contains "$OUT" "fallow-type-aware@" "sidecar: input false wins over enabled config"

OUT=$(INPUT_TYPE_AWARE=true INPUT_ROOT="$INSTALL_TMP/empty" FALLOW_VERSION="4.1.0" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
assert_contains "$OUT" "DRY RUN: npm install --prefix <tool-dir> --ignore-scripts fallow-type-aware@4.1.0" "sidecar: version input wins for sidecar version"

OUT=$(INPUT_ROOT="$INSTALL_TMP/empty" INPUT_TYPE_AWARE=bogus FALLOW_VERSION="" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
cmd_status=$?
if [ "$cmd_status" -ne 0 ]; then
  pass "sidecar: invalid type-aware input fails"
else
  fail "sidecar: invalid type-aware input fails" "expected non-zero exit"
fi
assert_contains "$OUT" "Invalid 'type-aware' input" "sidecar: invalid type-aware input explains failure"

# The auto decision reads the config that the fallow CLI resolves, so a
# typeAware setting in an `extends` base or a parent config counts. A mock CLI
# stands in for the installed one.
mkdir -p "$INSTALL_TMP/ta-extends" "$INSTALL_TMP/mock-enabled" \
  "$INSTALL_TMP/mock-disabled" "$INSTALL_TMP/mock-error" "$INSTALL_TMP/mock-json-error"
cat > "$INSTALL_TMP/ta-extends/.fallowrc.json" <<'JSON'
{"extends":["./base.json"]}
JSON
cat > "$INSTALL_TMP/ta-extends/base.json" <<'JSON'
{"typeAware":{"enabled":true}}
JSON
write_mock_config_cli() {
  local dir="$1" payload="$2"
  cat > "$dir/fallow" <<SH
#!/usr/bin/env bash
[ "\${1:-}" = "config" ] || exit 2
printf '%s\n' '$payload'
SH
  chmod +x "$dir/fallow"
}
write_mock_config_cli "$INSTALL_TMP/mock-enabled" '{"typeAware":{"enabled":true}}'
write_mock_config_cli "$INSTALL_TMP/mock-disabled" '{"typeAware":{"enabled":false}}'
printf '#!/usr/bin/env bash\necho "unrecognized subcommand" >&2\nexit 2\n' > "$INSTALL_TMP/mock-error/fallow"
chmod +x "$INSTALL_TMP/mock-error/fallow"
cat > "$INSTALL_TMP/mock-json-error/fallow" <<'SH'
#!/usr/bin/env bash
printf '%s\n' '{"protocol_version":1,"schema_version":1,"error":true,"message":"Failed to parse .fallowrc.json:\nunknown rule '\''unresolved-imports'\''","exit_code":2}'
exit 2
SH
chmod +x "$INSTALL_TMP/mock-json-error/fallow"

OUT=$(PATH="$INSTALL_TMP/mock-enabled:$PATH" INPUT_ROOT="$INSTALL_TMP/ta-extends" FALLOW_VERSION="" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
assert_contains "$OUT" "Type-aware sidecar enabled via the project fallow config" "sidecar: auto follows typeAware from an extends base"

OUT=$(PATH="$INSTALL_TMP/mock-disabled:$PATH" INPUT_ROOT="$INSTALL_TMP/ta-jsonc" FALLOW_VERSION="" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
assert_not_contains "$OUT" "fallow-type-aware@" "sidecar: the resolved config wins over the root config file"

OUT=$(PATH="$INSTALL_TMP/mock-error:$PATH" INPUT_ROOT="$INSTALL_TMP/ta-jsonc" FALLOW_VERSION="" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
assert_contains "$OUT" "::error::Fallow cannot load the project config. unrecognized subcommand" "sidecar: stderr config errors stop the install with cause"

OUT=$(PATH="$INSTALL_TMP/mock-json-error:$PATH" INPUT_ROOT="$INSTALL_TMP/ta-jsonc" FALLOW_VERSION="" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
assert_contains "$OUT" "::error::Fallow cannot load the project config. Failed to parse .fallowrc.json:%0Aunknown rule 'unresolved-imports'" "sidecar: JSON error envelope message is escaped in annotation"

# Windows cannot start the .mjs sidecar as a program. The CLI then starts Node
# with the sidecar as its script.
OUT=$(RUNNER_OS=Windows INPUT_ROOT="$INSTALL_TMP/empty" INPUT_TYPE_AWARE=true FALLOW_VERSION="" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
assert_contains "$OUT" "DRY RUN: env FALLOW_TYPE_AWARE_BIN=$(node -p 'process.execPath')" "sidecar: Windows starts the sidecar through Node"
assert_contains "$OUT" "DRY RUN: env FALLOW_TYPE_AWARE_SCRIPT=<tool-dir>/node_modules/fallow-type-aware/fallow-type-aware.mjs" "sidecar: Windows passes the sidecar as the Node script"

OUT=$(RUNNER_OS=Linux INPUT_ROOT="$INSTALL_TMP/empty" INPUT_TYPE_AWARE=true FALLOW_VERSION="" FALLOW_INSTALL_DRY_RUN=true bash "$DIR/../scripts/install.sh" 2>&1)
assert_contains "$OUT" "DRY RUN: env FALLOW_TYPE_AWARE_BIN=<tool-dir>/node_modules/fallow-type-aware/fallow-type-aware.mjs" "sidecar: Linux starts the sidecar directly"
assert_not_contains "$OUT" "FALLOW_TYPE_AWARE_SCRIPT" "sidecar: Linux sets no sidecar script"

# --- Binary verification integration ---
#
# Exercises the same verifier path used by install.sh against a controlled
# fake `node_modules/fallow` tree.
# We can't sign with the production key from a test, so we override the
# verifier with a test keypair via the verifyFn knob. The goal is to prove
# that bad signatures produce a non-zero exit, that good signatures
# produce a zero exit, and that the SKIP_ENV escape hatch is honored.

VERIFY_TMP=$(mktemp -d)
trap 'rm -rf "$INSTALL_TMP" "$VERIFY_TMP"' EXIT

PLATFORM_PKG=$(node -e "
const { getPlatformPackage } = require('$DIR/../../npm/fallow/scripts/platform-package');
let pkg;
if (process.platform !== 'linux') {
  pkg = getPlatformPackage(process.platform, process.arch);
} else {
  let lib;
  try { lib = require('detect-libc').familySync(); } catch {}
  pkg = getPlatformPackage(process.platform, process.arch, lib);
}
console.log(pkg);
" 2>&1)

if [ -z "$PLATFORM_PKG" ] || [ "$PLATFORM_PKG" = "null" ]; then
  echo "  (skipping binary verification tests on unsupported platform $(node -e 'console.log(process.platform + \"-\" + process.arch)'))"
else
  # Build a fake `node_modules/fallow` tree with our scripts and a fake
  # platform package. Use a generated keypair, sign the binaries with it,
  # and have the test invocation override the embedded production key.
  mkdir -p "$VERIFY_TMP/node_modules/fallow/scripts"
  mkdir -p "$VERIFY_TMP/node_modules/$PLATFORM_PKG"
  cp "$DIR/../../npm/fallow/scripts/verify-binary.js" "$VERIFY_TMP/node_modules/fallow/scripts/"
  cp "$DIR/../../npm/fallow/scripts/platform-package.js" "$VERIFY_TMP/node_modules/fallow/scripts/"

  # Generate a keypair, write both verified binaries, and sign them. Also write a
  # minimal package.json so require.resolve('@fallow-cli/<platform>/package.json')
  # succeeds.
  node -e "
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { privateKey, publicKey } = crypto.generateKeyPairSync('ed25519');
const der = publicKey.export({ format: 'der', type: 'spki' });
const rawPub = der.subarray(der.length - 32);
const dir = '$VERIFY_TMP/node_modules/$PLATFORM_PKG';
fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({ name: '$PLATFORM_PKG', version: '0.0.0' }));
const ext = process.platform === 'win32' ? '.exe' : '';
for (const base of ['fallow', 'fallow-similar-code']) {
  const bin = path.join(dir, base + ext);
  const data = Buffer.from('mock ' + base);
  fs.writeFileSync(bin, data);
  fs.writeFileSync(bin + '.sig', crypto.sign(null, data, privateKey));
}
fs.writeFileSync('$VERIFY_TMP/testkey.bin', rawPub);
fs.writeFileSync('$VERIFY_TMP/testkey.pem', privateKey.export({ format: 'pem', type: 'pkcs8' }));
"

  # Good sig + digest + override key -> ok=true via test injections.
  GOOD=$(cd "$VERIFY_TMP" && node -e "
const fs = require('node:fs');
const crypto = require('node:crypto');
const rawPub = fs.readFileSync('$VERIFY_TMP/testkey.bin');
const { verifyInstalled, _verifyWithKey } = require('fallow/scripts/verify-binary');
(async () => {
  const result = await verifyInstalled({
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: ({ binaryPath }) => crypto.createHash('sha256').update(fs.readFileSync(binaryPath)).digest('hex'),
  });
  if (!result.ok) { console.error('FAIL: ' + result.code + ': ' + result.message); process.exit(1); }
  console.log('OK ' + result.package);
})().catch((err) => { console.error(err.message); process.exit(1); });
" 2>&1)
  good_status=$?
  if [ "$good_status" -eq 0 ]; then
    pass "install verify: good signatures succeed"
  else
    fail "install verify: good signatures succeed" "exit $good_status, output: $GOOD"
  fi

  # Corrupt the fallow sig and confirm verifyInstalled returns a failure.
  ext=""
  if [ "$(node -p 'process.platform')" = "win32" ]; then ext=".exe"; fi
  node -e "
const fs = require('node:fs');
const p = '$VERIFY_TMP/node_modules/$PLATFORM_PKG/fallow${ext}.sig';
const sig = fs.readFileSync(p);
sig[0] ^= 0xff;
fs.writeFileSync(p, sig);
"

  BAD=$(cd "$VERIFY_TMP" && node -e "
const fs = require('node:fs');
const crypto = require('node:crypto');
const rawPub = fs.readFileSync('$VERIFY_TMP/testkey.bin');
const { verifyInstalled, _verifyWithKey } = require('fallow/scripts/verify-binary');
(async () => {
  const result = await verifyInstalled({
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: ({ binaryPath }) => crypto.createHash('sha256').update(fs.readFileSync(binaryPath)).digest('hex'),
  });
  if (result.ok) { console.error('FAIL: expected ok=false'); process.exit(2); }
  console.log('FAILED ' + result.code + ' ' + (result.binary || ''));
  process.exit(1);
})().catch((err) => { console.error(err.message); process.exit(2); });
" 2>&1)
  bad_status=$?
  if [ "$bad_status" -eq 1 ]; then
    pass "install verify: bad signature aborts with non-zero exit"
  else
    fail "install verify: bad signature aborts with non-zero exit" "exit $bad_status, output: $BAD"
  fi
  assert_contains "$BAD" "FAILED sig-invalid" "install verify: bad signature reports sig-invalid"
  assert_contains "$BAD" "fallow" "install verify: bad signature names the offending binary"

  node -e "
const crypto = require('node:crypto');
const fs = require('node:fs');
const privateKey = crypto.createPrivateKey(fs.readFileSync('$VERIFY_TMP/testkey.pem', 'utf8'));
const bin = '$VERIFY_TMP/node_modules/$PLATFORM_PKG/fallow${ext}';
fs.writeFileSync(bin + '.sig', crypto.sign(null, fs.readFileSync(bin), privateKey));
"

  DIGEST_BAD=$(cd "$VERIFY_TMP" && node -e "
const fs = require('node:fs');
const crypto = require('node:crypto');
const rawPub = fs.readFileSync('$VERIFY_TMP/testkey.bin');
const { verifyInstalled, _verifyWithKey } = require('fallow/scripts/verify-binary');
(async () => {
  const result = await verifyInstalled({
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: ({ binaryPath }) => {
      const digest = crypto.createHash('sha256').update(fs.readFileSync(binaryPath)).digest('hex');
      return /fallow/.test(binaryPath) ? '0'.repeat(64) : digest;
    },
  });
  if (result.ok) { console.error('FAIL: expected ok=false'); process.exit(2); }
  console.log('FAILED ' + result.code + ' ' + (result.binary || ''));
  process.exit(1);
})().catch((err) => { console.error(err.message); process.exit(2); });
" 2>&1)
  digest_bad_status=$?
  if [ "$digest_bad_status" -eq 1 ]; then
    pass "install verify: digest mismatch aborts with non-zero exit"
  else
    fail "install verify: digest mismatch aborts with non-zero exit" "exit $digest_bad_status, output: $DIGEST_BAD"
  fi
  assert_contains "$DIGEST_BAD" "FAILED digest-mismatch" "install verify: digest mismatch reports digest-mismatch"
  assert_contains "$DIGEST_BAD" "fallow" "install verify: digest mismatch names the offending binary"

  # sig-missing: binary present, .sig file absent (partial-deploy scenario,
  # most likely real-world failure mode after a botched release).
  rm -f "$VERIFY_TMP/node_modules/$PLATFORM_PKG/fallow${ext}.sig"
  MISSING=$(cd "$VERIFY_TMP" && node -e "
const fs = require('node:fs');
const crypto = require('node:crypto');
const rawPub = fs.readFileSync('$VERIFY_TMP/testkey.bin');
const { verifyInstalled, _verifyWithKey } = require('fallow/scripts/verify-binary');
(async () => {
  const result = await verifyInstalled({
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: ({ binaryPath }) => crypto.createHash('sha256').update(fs.readFileSync(binaryPath)).digest('hex'),
  });
  if (result.ok) { console.error('FAIL: expected ok=false'); process.exit(2); }
  console.log('FAILED ' + result.code + ' ' + (result.binary || ''));
  process.exit(1);
})().catch((err) => { console.error(err.message); process.exit(2); });
" 2>&1)
  missing_status=$?
  if [ "$missing_status" -eq 1 ]; then
    pass "install verify: missing .sig file aborts with non-zero exit"
  else
    fail "install verify: missing .sig file aborts with non-zero exit" "exit $missing_status, output: $MISSING"
  fi
  assert_contains "$MISSING" "FAILED sig-missing" "install verify: missing .sig reports sig-missing"
  assert_contains "$MISSING" "fallow" "install verify: missing .sig names the offending binary"

  # Restore a valid-length .sig so the skip-env test sees an otherwise
  # intact-but-wrong setup.
  node -e "
const fs = require('node:fs');
fs.writeFileSync('$VERIFY_TMP/node_modules/$PLATFORM_PKG/fallow${ext}.sig', Buffer.alloc(64));
"

  # FALLOW_SKIP_BINARY_VERIFY=1 with intact-but-wrong setup short-circuits.
  SKIP=$(cd "$VERIFY_TMP" && FALLOW_SKIP_BINARY_VERIFY=1 node -e "
const { verifyInstalled } = require('fallow/scripts/verify-binary');
(async () => {
  const result = await verifyInstalled();
  console.log(JSON.stringify(result));
})().catch((err) => { console.error(err.message); process.exit(1); });
" 2>&1)
  skip_status=$?
  if [ "$skip_status" -eq 0 ]; then
    pass "install verify: FALLOW_SKIP_BINARY_VERIFY short-circuits"
  else
    fail "install verify: FALLOW_SKIP_BINARY_VERIFY short-circuits" "exit $skip_status, output: $SKIP"
  fi
  assert_contains "$SKIP" "skipped" "install verify: skip env reports skipped=true"
fi

for report in "$FIXTURES"/*.json; do
  if jq -e '.protocol_version == 1' "$report" >/dev/null; then
    pass "v4 report: $(basename "$report")"
  else
    fail "v4 report" "$report has no protocol_version 1"
  fi
done
while read -r setting hint; do
  out=$(env "$setting" bash "$DIR/../scripts/removed-inputs.sh" 2>&1)
  if [ "$?" = 2 ] && [[ "$out" == *"$hint"* ]]; then
    pass "migration: $setting"
  else
    fail "migration: $setting" "$out"
  fi
done <<'INPUTS'
INPUT_DUPES_MODE=false .fallowrc duplication.mode
INPUT_DUPES_MODE=strict .fallowrc duplication.mode: "exact"
INPUT_DUPES_MODE=mild .fallowrc duplication.mode: "exact"
INPUT_DUPES_MODE=weak duplication.normalization.ignoreStringValues: true
INPUT_DUPES_MODE=semantic duplication.normalization.consistentIdentifiers: false
INPUT_MIN_TOKENS=false .fallowrc duplication.minTokens
INPUT_MIN_LINES=false .fallowrc duplication.minLines
INPUT_THRESHOLD=false .fallowrc duplication.threshold
INPUT_SKIP_LOCAL=false .fallowrc duplication.skipLocal
INPUT_CROSS_LANGUAGE=false .fallowrc duplication.crossLanguage
INPUT_IGNORE_IMPORTS=false .fallowrc duplication.ignoreImports
INPUT_MAX_CYCLOMATIC=false .fallowrc health.maxCyclomatic
INPUT_MAX_COGNITIVE=false .fallowrc health.maxCognitive
INPUT_MAX_CRAP=false .fallowrc health.maxCrap
INPUT_MAX_FILE_LINES=false .fallowrc health.maxFileLines
INPUT_TOP=false args --top
INPUT_SORT=false args --sort
INPUT_FILE_SCORES=false args --file-scores
INPUT_HOTSPOTS=false args --hotspots
INPUT_TARGETS=false args --targets
INPUT_COMPLEXITY=false args --complexity
INPUT_SINCE=false args --since
INPUT_MIN_COMMITS=false args --min-commits
INPUT_MIN_INVOCATIONS_HOT=false args --min-invocations-hot
INPUT_MIN_OBSERVATION_VOLUME=false args --min-observation-volume
INPUT_LOW_TRAFFIC_THRESHOLD=false args --low-traffic-threshold
INPUT_PRODUCTION_DEAD_CODE=false .fallowrc production.deadCode
INPUT_DEAD_CODE_BASELINE=false baseline
INPUT_PRODUCTION_HEALTH=false .fallowrc production.health
INPUT_HEALTH_BASELINE=false baseline
INPUT_PRODUCTION_DUPES=false .fallowrc production.duplication
INPUT_DUPES_BASELINE=false baseline
INPUT_INCLUDE_ENTRY_EXPORTS=false .fallowrc includeEntryExports
INPUT_TYPE_AWARE_PROJECTS=false .fallowrc typeAware.projects
INPUT_TYPE_AWARE_REQUIRE=false .fallowrc typeAware.require
INPUT_COMMAND=check command: dead-code
INPUT_ISSUE_TYPES=cycles,circular-deps only-rules: cycles
INPUT_COMMAND=dupes command: duplication
INPUT_ONLY=health only-analyses
INPUT_SKIP=health skip-analyses
INPUT_FAIL_ON_ISSUES=false findings-gate
INPUTS

RUNNER_TMP="$INSTALL_TMP/runner"
mkdir -p "$RUNNER_TMP/bin"

cat > "$RUNNER_TMP/bin/fallow" <<'SH'
#!/usr/bin/env bash
case "$1" in
  config) echo '{}' ;;
  report)
    if [[ "$*" == *--changed-files* ]]; then exit 1; fi
    echo '[]' ;;
  *)
    printf '%s\n' "$*" > "$PWD/args"
    printf '%s\n' "$@" > "$PWD/argv"
    printf '%s\n' "$FALLOW_CI_FINDINGS" > "$PWD/findings-gate"
    printf '%s\n' "$FALLOW_CI_BASELINE" > "$PWD/ci-baseline"
    printf 'coverage=%s\ncoverage-root=%s\n' "$FALLOW_COVERAGE" "$FALLOW_COVERAGE_ROOT" > "$PWD/coverage-env"
    cat "$MOCK_GATE_ENVELOPE"
    if [ -n "${MOCK_STDERR:-}" ]; then printf '%s\n' "$MOCK_STDERR" >&2; fi
    exit 1 ;;
esac
SH
chmod +x "$RUNNER_TMP/bin/fallow"

while read -r old replacement; do
  rm -f "$RUNNER_TMP/argv"
  out=$(cd "$RUNNER_TMP" && PATH="$RUNNER_TMP/bin:$PATH" INPUT_COMMAND="$old" \
    bash "$DIR/../scripts/analyze.sh" 2>&1)
  if [ "$?" = 2 ] && [ ! -e "$RUNNER_TMP/argv" ]; then
    assert_contains "$out" "command: $replacement" "reject $old before analysis"
  else
    fail "reject $old before analysis" "$out"
  fi
done <<'RETIRED_COMMANDS'
check dead-code
dupes duplication
RETIRED_COMMANDS

for code in 0 1 2 8 invalid; do
  file="$RUNNER_TMP/$code.json"
  if [ "$code" = invalid ]; then
    jq '.protocol_version = 2' "$FIXTURES/duplication.json" > "$file"
    code=2
  else
    jq --argjson code "$code" '.exit_code = $code | .gate_outcomes = {"example":{"status":"fail","enforced":true}}' "$FIXTURES/duplication.json" > "$file"
  fi
  out=$(cd "$RUNNER_TMP" && PATH="$RUNNER_TMP/bin:$PATH" MOCK_GATE_ENVELOPE="$file" \
    MOCK_STDERR="Error: failed to write SARIF file" \
    INPUT_COMMAND=architecture INPUT_REPORT_ONLY=true INPUT_FAIL_ON_FINDINGS=true INPUT_ONLY_RULES="cycles, policy-violation" INPUT_ROOT=. GITHUB_ENV="$RUNNER_TMP/env" GITHUB_OUTPUT="$RUNNER_TMP/output" \
    bash "$DIR/../scripts/analyze.sh" 2>&1)
  status=$?
  if [ "$status" = "$code" ]; then
    pass "report verdict: $(basename "$file")"
  else
    fail "report verdict: $(basename "$file")" "exit $status: $out"
  fi
  assert_contains "$(cat "$RUNNER_TMP/argv")" "--fail-on-findings" "request warning promotion"
  assert_contains "$(cat "$RUNNER_TMP/args")" "--report-only" "request report-only"
  if [ "$code" = 2 ]; then
    assert_contains "$out" "fallow: Error: failed to write SARIF file" "exit code 2 shows the reason: $(basename "$file")"
  fi
  if [ "$code" = 0 ]; then
    assert_contains "$(cat "$RUNNER_TMP/argv")" "--only-rules=cycles, policy-violation" "pass --only-rules as one argument"
    assert_contains "$(cat "$RUNNER_TMP/output")" "findings=$(jq .summary.total_findings "$file")" "report total"
  fi
done

run_health_gate() {
  local report=$1 command=$2
  shift 2
  : > "$gate_output"
  (cd "$RUNNER_TMP" && env PATH="$RUNNER_TMP/bin:$PATH" MOCK_GATE_ENVELOPE="$report" \
    INPUT_COMMAND="$command" INPUT_ROOT=. GITHUB_ENV="$RUNNER_TMP/env" GITHUB_OUTPUT="$gate_output" \
    "$@" bash "$DIR/../scripts/analyze.sh" 2>&1)
}
source "$DIR/health-gates.sh" INPUT_ "$RUNNER_TMP/output" gates_failed gates_skipped
check_inputs_per_command action "$DIR/../../action.yml"
out=$(INPUT_COMMAND=health INPUT_FAIL_ON_REGRESSION=true INPUT_GATE=all bash "$DIR/../scripts/check-inputs.sh" 2>&1)
assert_contains "$out" "::error::command: health does not accept fail-on-regression. Remove fail-on-regression, or use it with command: dead-code or architecture, or no command." \
  "the error names the input, the commands and the correction"
assert_contains "$out" "::error::command: health does not accept gate. Remove gate, or use it with command: audit." \
  "the error lists each input"

# The first step checks the inputs, so a wrong input stops the job before the
# install and before mutation testing.
first_step=$(awk '/^    - name:/ { steps++ } steps == 1' "$DIR/../../action.yml")
assert_contains "$first_step" "action/scripts/check-inputs.sh" "the first step checks the inputs"
assert_contains "$first_step" 'INPUT_ARGS: ${{ inputs.args }}' "the first step passes INPUT_ARGS"
out=$(INPUT_ARGS="--no-cache --summary" bash "$DIR/../scripts/check-inputs.sh" 2>&1)
assert_contains "rc=$?" "rc=2" "--summary in the args input stops the job"
assert_contains "$out" "Remove --summary." "the error names --summary"
INPUT_ARGS="-- --summary" bash "$DIR/../scripts/check-inputs.sh"
assert_contains "rc=$?" "rc=0" "a path with the name --summary is valid after --"
while read -r input _; do
  variable="INPUT_$(printf '%s' "$input" | tr '[:lower:]-' '[:upper:]_')"
  assert_contains "$first_step" "$variable: \${{ inputs.$input }}" "the first step passes $variable"
done < <(source "$DIR/../scripts/input-rules.sh"; input_rules)

while read -r setting flag value command; do
  rm -f "$RUNNER_TMP/argv"
  out=$(cd "$RUNNER_TMP" && env PATH="$RUNNER_TMP/bin:$PATH" MOCK_GATE_ENVELOPE="$RUNNER_TMP/0.json" \
    INPUT_COMMAND="$command" "INPUT_$setting=$value" INPUT_ROOT=. \
    GITHUB_ENV="$RUNNER_TMP/env" GITHUB_OUTPUT="$RUNNER_TMP/output" \
    bash "$DIR/../scripts/analyze.sh" 2>&1)
  if [ "$?" = 0 ]; then
    expected="$flag"$'\n'"$value"
    if [ "$flag" = --skip-rules ]; then expected="$flag=$value"; fi
    assert_contains "$(cat "$RUNNER_TMP/argv")" "$expected" "pass $flag as one argument"
  else
    fail "pass $flag as one argument" "$out"
  fi
done <<'SELECTIONS'
SKIP_RULES --skip-rules unused-export,unused-deps dead-code
ONLY_ANALYSES --only-analyses dead-code,duplication
SKIP_ANALYSES --skip-analyses duplication,health audit
SELECTIONS

for args in $'--no-cache\n--fail-on-parse-error' $'--no-cache\r\n\r\n  --fail-on-parse-error' $'\n  --no-cache\n\t--fail-on-parse-error\n'; do
  rm -f "$RUNNER_TMP/argv"
  args="$args *"
  if out=$(cd "$RUNNER_TMP" && env PATH="$RUNNER_TMP/bin:$PATH" MOCK_GATE_ENVELOPE="$RUNNER_TMP/0.json" \
    INPUT_COMMAND=dead-code INPUT_ARGS="$args" INPUT_ROOT=. \
    GITHUB_ENV="$RUNNER_TMP/env" GITHUB_OUTPUT="$RUNNER_TMP/output" \
    bash "$DIR/../scripts/analyze.sh" 2>&1); then
    assert_contains "$(cat "$RUNNER_TMP/argv")" $'--no-cache\n--fail-on-parse-error\n*' "pass each line and keep a literal star"
  else
    fail "pass each line and keep a literal star" "$out"
  fi
done

out=$(INPUT_ARGS=$'--no-cache\n--summary' bash "$DIR/../scripts/check-inputs.sh" 2>&1)
assert_contains "rc=$?" "rc=2" "reject --summary on a later line"

run_fix_preview() {
  rm -f "$RUNNER_TMP/argv"
  (cd "$RUNNER_TMP" && PATH="$RUNNER_TMP/bin:$PATH" MOCK_GATE_ENVELOPE="$FIXTURES/fix.json" \
    INPUT_COMMAND=fix INPUT_DRY_RUN="$1" INPUT_ARGS="$2" INPUT_ROOT=. \
    GITHUB_ENV="$RUNNER_TMP/env" GITHUB_OUTPUT="$RUNNER_TMP/output" \
    bash "$DIR/../scripts/analyze.sh" 2>&1)
}
out=$(run_fix_preview true "")
if [ "$?" = 0 ] && grep -qx -- '--dry-run' "$RUNNER_TMP/argv" && ! grep -Eq '^--(yes|force|plan)' "$RUNNER_TMP/argv"; then
  pass "fix requests a preview"
else
  fail "fix requests a preview" "$out"
fi
for option in "" "--yes" $'--no-cache\n--yes' "--force" "--plan preview.json" "--plan=preview.json"; do
  dry_run=true
  [ -n "$option" ] || dry_run=false
  out=$(run_fix_preview "$dry_run" "$option")
  if [ "$?" = 2 ] && [ ! -e "$RUNNER_TMP/argv" ]; then
    assert_contains "$out" "fallow fix --plan <FILE>" "fix rejects ${option:-an apply request} before analysis"
  else
    fail "fix rejects ${option:-an apply request} before analysis" "$out"
  fi
done

echo '[]' > "$RUNNER_TMP/fallow-changed-files.json"
out=$(cd "$RUNNER_TMP" && FALLOW_BIN="$RUNNER_TMP/bin/fallow" CHANGED_SINCE=main GITHUB_STEP_SUMMARY=summary bash "$DIR/../scripts/summary.sh" 2>&1)
if [ "$?" = 2 ] && [ ! -s "$RUNNER_TMP/summary" ]; then
  pass "failed scope stops publication"
else
  fail "failed scope stops publication" "$out"
fi
# --- Typed Action script integration tests ---

echo ""
echo "=== Typed Action script integration ==="

ACTION_TYPED_WORK=$(mktemp -d)
ACTION_TYPED_BIN="$ACTION_TYPED_WORK/bin"
ACTION_TYPED_LOG="$ACTION_TYPED_WORK/mock.log"
SCRIPTS_DIR="$DIR/../scripts"
mkdir -p "$ACTION_TYPED_BIN"

cat > "$ACTION_TYPED_BIN/fallow" <<'SH'
#!/usr/bin/env bash
printf 'fallow %s\n' "$*" >> "$MOCK_LOG"
printf 'summary_scope=%s\n' "${FALLOW_SUMMARY_SCOPE:-}" >> "$MOCK_LOG"
if [ "${1:-}" = "ci" ]; then
  if [ "${2:-}" = "post-pr-comment" ]; then
    if [ "${MOCK_POST_COMMENT_FAIL:-}" = "1" ]; then
      printf '{"error":true,"message":"403 Resource not accessible by integration"}\n'
      exit 1
    fi
    printf '{"action":"create","marker_id":"fallow-results","body":"smoke"}\n'
    exit 0
  fi
  if [ "${2:-}" = "post-check-run" ]; then
    if [ "${MOCK_POST_CHECK_RUN_FAIL:-}" = "1" ]; then
      printf '{"error":true,"message":"403 Resource not accessible by integration\\n::error::injected"}\n'
      exit 1
    fi
    printf '[{"id":1,"name":"Fallow","head_sha":"head456"}]\n'
    exit 0
  fi
  if [ "${2:-}" = "post-review" ]; then
    if [ -n "${MOCK_CAPTURE_ENVELOPE:-}" ]; then
      previous=""
      for arg in "$@"; do
        if [ "$previous" = "--envelope" ]; then
          cp "$arg" "$MOCK_CAPTURE_ENVELOPE"
        fi
        previous="$arg"
      done
    fi
    case "${MOCK_POST_REVIEW_ERRORS:-}" in
      apply)
        printf '{"action":"post_review","comments_posted":1,"apply_errors":["resolve failed"],"post_errors":[],"apply_hint":"refresh provider state","failed_fingerprints":["a"],"unapplied_fingerprints":["a"]}\n'
        ;;
      *)
        printf '{"action":"post_review","comments_posted":1,"apply_errors":[],"post_errors":[]}\n'
        ;;
    esac
    exit 0
  fi
  printf '{"schema":"fallow-review-reconcile/v1","stale":[]}\n'
  exit 0
fi
if [ "${1:-}" = "report" ] && [ "${MOCK_LEGACY_REPORT_TARGETS:-}" = "1" ]; then
  echo 'fallow report supports --format github-annotations, github-summary, codeclimate, or sarif only' >&2
  exit 2
fi
if [ "${MOCK_RENDER_FAILURE:-}" = "1" ]; then
  printf '%s\n' "${MOCK_RENDER_STDERR:-saved audit envelope is missing required field \`version\`}" >&2
  exit 2
fi
format=""
workspace=""
previous=""
for arg in "$@"; do
  case "$previous" in
    --format) format="$arg" ;;
    --workspace) workspace="$arg" ;;
  esac
  previous="$arg"
done
# Same marker precedence as the CLI: FALLOW_COMMENT_ID, then the
# --workspace suffix, then the command default (fallow-security for security,
# else fallow-results).
marker_base="fallow-results"
[ "${FALLOW_COMMAND:-}" = "security" ] && marker_base="fallow-security"
marker_id="$marker_base"
[ -n "$workspace" ] && marker_id="${marker_base}-$workspace"
[ -n "${FALLOW_COMMENT_ID:-}" ] && marker_id="$FALLOW_COMMENT_ID"
case "$format" in
  pr-comment-github)
    # MOCK_BASELINE_ADVISORY mirrors what the real renderer emits for a rotted
    # baseline with the gate armed: the advisory plus the gate inventory in the
    # body's status blockquote, and one decision row per armed gate.
    if [ -n "${FALLOW_PR_DECISION_FILE:-}" ] && [ "${MOCK_SKIP_DECISION_SIDECAR:-}" != "1" ]; then
      if [ "${MOCK_MALFORMED_DECISION_SIDECAR:-}" = "1" ]; then
        printf '{"schema":"fallow-pr-decision/v1"}\n' > "$FALLOW_PR_DECISION_FILE"
      elif [ "${MOCK_BASELINE_ADVISORY:-}" = "1" ]; then
        printf '{"schema":"fallow-pr-decision/v1","title":"Fallow","conclusion":"success","gates":[{"id":"dead-code","label":"Dead code","status":"success","observed":"0 findings","threshold":null,"scope":"new code"},{"id":"stale-baseline","label":"Stale baseline","status":"failure","observed":"fail","threshold":null,"scope":"this run"}],"annotations":[{"path":"src/a.ts","line":12,"level":"warning","title":"fallow/unused-export","message":"Unused export","raw_details":null}],"details":{"summary_markdown":"Clean","full_report_path":null,"details_url":null}}\n' > "$FALLOW_PR_DECISION_FILE"
      else
        printf '{"schema":"fallow-pr-decision/v1","title":"Fallow","conclusion":"success","gates":[],"annotations":[],"details":{"summary_markdown":"Clean","full_report_path":null,"details_url":null}}\n' > "$FALLOW_PR_DECISION_FILE"
      fi
    fi
    if [ -n "${FALLOW_PR_DETAILS_FILE:-}" ]; then
      printf '{"schema":"fallow-pr-details/v1","title":"Fallow","sections":[]}\n' > "$FALLOW_PR_DETAILS_FILE"
    fi
    printf '<!-- fallow-id: %s -->\n### Fallow smoke\n\nGenerated by fallow.\n' "$marker_id"
    if [ "${MOCK_BASELINE_ADVISORY:-}" = "1" ]; then
      printf '\n> **Baseline matched nothing.** All 8 saved entries went unmatched. Paths may have changed, or the baseline was saved elsewhere. Re-save it from a whole-project run. Gates: failed stale-baseline.\n'
    fi
    ;;
  review-github)
    if [ "${MOCK_V3_REVIEW:-}" = "1" ]; then
      cat <<'JSON'
{"event":"COMMENT","body":"### Fallow smoke\n\n<!-- fallow-review -->","summary":{"body":"### Fallow smoke\n\n<!-- fallow-review -->","fingerprint":"aaaaaaaaaaaaaaaa"},"comments":[{"path":"src/a.ts","line":9,"side":"RIGHT","body":"**error** `fallow/unused-export`: smoke\n\n<!-- fallow-fingerprint:v4: 0123456789abcdef -->","fingerprint":"0123456789abcdef"}],"marker_regex":"^<!-- fallow-fingerprint:v4: ((?:[a-z]+:)?[0-9a-f]{16}) -->\\s*$","marker_regex_flags":"m","meta":{"schema":"fallow-review-envelope/v3","provider":"github","check_conclusion":"failure"}}
JSON
      exit 0
    fi
    if [ "${MOCK_ZERO_REVIEW:-}" = "1" ]; then
      cat <<'JSON'
{"event":"COMMENT","body":"### Fallow smoke\n\n<!-- fallow-review -->","comments":[],"meta":{"schema":"fallow-review-envelope/v1","provider":"github"}}
JSON
      exit 0
    fi
    cat <<'JSON'
{"event":"COMMENT","body":"### Fallow smoke\n\n<!-- fallow-review -->","comments":[{"path":"src/a.ts","line":1,"side":"RIGHT","body":"**warn** `fallow/smoke`: smoke\n\n<!-- fallow-fingerprint: abc -->","fingerprint":"abc"}],"meta":{"schema":"fallow-review-envelope/v1","provider":"github"}}
JSON
    ;;
  github-annotations)
    printf '::notice file=src/a.ts,line=1::smoke\n'
    ;;
  github-summary)
    printf '# Fallow smoke\n'
    ;;
  *)
    printf '{}\n'
    ;;
esac
if [ "${MOCK_LEGACY_FINDINGS_EXIT:-}" = "1" ] && [ "${1:-}" != "report" ]; then
  exit 1
fi
SH
chmod +x "$ACTION_TYPED_BIN/fallow"

cat > "$ACTION_TYPED_BIN/gh" <<'SH'
#!/usr/bin/env bash
printf 'gh %s\n' "$*" >> "$MOCK_LOG"
if [ "${1:-}" = "pr" ] && [ "${2:-}" = "diff" ]; then
  printf 'diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -0,0 +1 @@\n+export const a = 1;\n'
  exit 0
fi
if [ "${1:-}" = "api" ]; then
  if printf '%s\n' "$*" | grep -q -- '--input -'; then
    cat > /dev/null
  fi
  if printf '%s\n' "$*" | grep -q -- '--jq'; then
    if [ "${MOCK_EXISTING_REVIEW:-}" = "1" ] && printf '%s\n' "$*" | grep -q 'issues/123/comments'; then
      printf '777\n'
    fi
    exit 0
  fi
  printf '{}\n'
fi
SH
chmod +x "$ACTION_TYPED_BIN/gh"

printf '{"kind":"dead-code","schema_version":9}\n' > "$ACTION_TYPED_WORK/fallow-results.json"
printf 'FALLOW_ANALYSIS_ARGS=(dead-code --format json --root .)\n' > "$ACTION_TYPED_WORK/fallow-analysis-args.sh"
(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_TYPED_LOG" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    GITHUB_SHA="abc123" \
    GITHUB_API_URL="https://ghe.example/api/v3" \
    GITHUB_OUTPUT="$ACTION_TYPED_WORK/comment-step.out" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_RENDER_PATH_PREFIX_SET="1" \
    FALLOW_RENDER_PATH_PREFIX="custom/base" \
    FALLOW_SUMMARY_SCOPE="diff" \
    bash "$SCRIPTS_DIR/comment.sh" > /dev/null
  COMMENT_DECISION_OUT=$(awk -F= '/^decision_file=/{v=$2} END{print v}' "$ACTION_TYPED_WORK/comment-step.out")
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_TYPED_LOG" \
    GH_TOKEN="test" \
    EVENT_NAME="pull_request" \
    GH_REPO="owner/repo" \
    GITHUB_SHA="abc123" \
    GITHUB_API_URL="https://ghe.example/api/v3" \
    PR_HEAD_SHA="head456" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_PRE_RENDERED_DECISION="$COMMENT_DECISION_OUT" \
    bash "$SCRIPTS_DIR/check-run.sh" > /dev/null
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_TYPED_LOG" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_RENDER_PATH_PREFIX_SET="1" \
    GITHUB_API_URL="https://ghe.example/api/v3" \
    FALLOW_RENDER_PATH_PREFIX="custom/base" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    bash "$SCRIPTS_DIR/review.sh" > /dev/null
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_TYPED_LOG" \
    MOCK_ZERO_REVIEW="1" \
    MOCK_EXISTING_REVIEW="1" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    bash "$SCRIPTS_DIR/review.sh" > "$ACTION_TYPED_WORK/review-clean.out"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_TYPED_LOG" \
    MOCK_V3_REVIEW="1" \
    MOCK_CAPTURE_ENVELOPE="$ACTION_TYPED_WORK/posted-v3-envelope.json" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    bash "$SCRIPTS_DIR/review.sh" > "$ACTION_TYPED_WORK/review-v3.out"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_TYPED_LOG" \
    MOCK_POST_REVIEW_ERRORS="apply" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    bash "$SCRIPTS_DIR/review.sh" > "$ACTION_TYPED_WORK/review-apply-error.out"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_TYPED_LOG" \
    MOCK_RENDER_FAILURE="1" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="dead-code" \
    bash "$SCRIPTS_DIR/comment.sh" > "$ACTION_TYPED_WORK/comment-render-failure.out"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_TYPED_LOG" \
    MOCK_RENDER_FAILURE="1" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_DIFF_FILE="$ACTION_TYPED_WORK/fallow-pr.diff" \
    bash "$SCRIPTS_DIR/review.sh" > "$ACTION_TYPED_WORK/review-render-failure.out"
)
ACTION_TYPED_OUT=$(cat "$ACTION_TYPED_LOG")
assert_contains "$ACTION_TYPED_OUT" "--format pr-comment-github" "comment.sh invokes typed PR comment format"

# The renderer picks the sticky marker. comment.sh posts with that marker, so
# a job scoped to one workspace gets its own sticky comment.
for case_spec in "app||fallow-results-app" "app|custom-id|custom-id" "||fallow-results"; do
  IFS='|' read -r case_workspace case_comment_id case_marker <<< "$case_spec"
  ACTION_MARKER_LOG="$ACTION_TYPED_WORK/marker-${case_marker}.log"
  (
    cd "$ACTION_TYPED_WORK"
    PATH="$ACTION_TYPED_BIN:$PATH" \
      MOCK_LOG="$ACTION_MARKER_LOG" \
      GH_TOKEN="test" \
      PR_NUMBER="123" \
      GH_REPO="owner/repo" \
      FALLOW_COMMAND="dead-code" \
      INPUT_WORKSPACE="$case_workspace" \
      FALLOW_COMMENT_ID="$case_comment_id" \
      bash "$SCRIPTS_DIR/comment.sh" > /dev/null
  )
  assert_contains "$(grep 'post-pr-comment' "$ACTION_MARKER_LOG" | sed 's/$/<end>/' || true)" "--marker-id ${case_marker}<end>" \
    "comment.sh posts marker ${case_marker} (workspace '${case_workspace}', comment-id '${case_comment_id}')"
done
# Security runs default to the isolated fallow-security marker and still honor
# an explicit FALLOW_COMMENT_ID override.
for sec_case in "|fallow-security" "custom-sec|custom-sec"; do
  IFS='|' read -r sec_comment_id sec_marker <<< "$sec_case"
  ACTION_SEC_MARKER_LOG="$ACTION_TYPED_WORK/security-marker-${sec_marker}.log"
  (
    cd "$ACTION_TYPED_WORK"
    PATH="$ACTION_TYPED_BIN:$PATH" \
      MOCK_LOG="$ACTION_SEC_MARKER_LOG" \
      GH_TOKEN="test" \
      PR_NUMBER="123" \
      GH_REPO="owner/repo" \
      FALLOW_COMMAND="security" \
      FALLOW_COMMENT_ID="$sec_comment_id" \
      bash "$SCRIPTS_DIR/comment.sh" > /dev/null
  )
  assert_contains "$(grep 'post-pr-comment' "$ACTION_SEC_MARKER_LOG" | sed 's/$/<end>/' || true)" "--marker-id ${sec_marker}<end>" \
    "comment.sh posts security marker ${sec_marker} (comment-id '${sec_comment_id}')"
done
assert_contains "$ACTION_TYPED_OUT" "--format review-github" "review.sh invokes typed GitHub review format"
assert_contains "$ACTION_TYPED_OUT" "report --from fallow-results.json" "GitHub renderers reuse the saved analysis envelope"
assert_contains "$ACTION_TYPED_OUT" "--report-path-prefix custom/base" "GitHub renderers preserve presentation path prefixes"
assert_contains "$ACTION_TYPED_OUT" "summary_scope=diff" "comment.sh passes FALLOW_SUMMARY_SCOPE to typed PR comment render"
ACTION_BLANK_SUMMARY_SCOPE_COUNT=$(printf '%s\n' "$ACTION_TYPED_OUT" | grep -c '^summary_scope=$' || true)
if [ "$ACTION_BLANK_SUMMARY_SCOPE_COUNT" -ge 1 ]; then
  pass "review.sh does not receive FALLOW_SUMMARY_SCOPE by default"
else
  fail "review.sh does not receive FALLOW_SUMMARY_SCOPE by default" "$ACTION_TYPED_OUT"
fi
assert_contains "$ACTION_TYPED_OUT" "fallow ci post-review --provider github" "review.sh invokes GitHub review post command"
assert_contains "$(cat "$ACTION_TYPED_WORK/review-clean.out")" \
  "0 resolution replies posted, 0 threads resolved" \
  "review.sh exposes successful reconciliation counters"
assert_not_contains "$(cat "$ACTION_TYPED_WORK/review-clean.out")" "fallow post-review incomplete" \
  "review.sh stays quiet when reconciliation fully succeeds"
assert_contains "$(cat "$ACTION_TYPED_WORK/review-apply-error.out")" \
  "::warning::fallow post-review incomplete: refresh provider state" \
  "review.sh warns when applying reconciliation is incomplete"
assert_contains "$(cat "$ACTION_TYPED_WORK/review-apply-error.out")" \
  "(unapplied fingerprints: a)" \
  "review.sh names the fingerprints reconciliation did not apply"
ACTION_V3_POSTED="$ACTION_TYPED_WORK/posted-v3-envelope.json"
if [ -s "$ACTION_V3_POSTED" ]; then
  pass "review.sh posts a v3 review envelope"
else
  fail "review.sh posts a v3 review envelope" "$(cat "$ACTION_TYPED_WORK/review-v3.out")"
fi
assert_contains "$(cat "$ACTION_V3_POSTED" 2>/dev/null)" "fallow-fingerprint:v4: 0123456789abcdef" \
  "review.sh keeps the v4 marker in the posted comment body"
assert_contains "$ACTION_TYPED_OUT" "fallow ci post-pr-comment --provider github" "comment.sh invokes GitHub PR comment post command"
assert_contains "$ACTION_TYPED_OUT" "fallow ci post-check-run --provider github" "check-run.sh invokes GitHub Check Run post command"
for operation in post-pr-comment post-review post-check-run; do
  assert_contains "$(grep -F "fallow ci $operation " <<< "$ACTION_TYPED_OUT")" "--api-url https://ghe.example/api/v3" \
    "$operation uses the GitHub runner API URL"
done
assert_contains "$ACTION_TYPED_OUT" "--head-sha head456" "check-run.sh posts Check Run against the PR head SHA"
assert_contains "$(cat "$ACTION_TYPED_WORK/comment-render-failure.out")" \
  'saved audit envelope is missing required field `version`' \
  "comment.sh surfaces saved-render stderr"
assert_contains "$(cat "$ACTION_TYPED_WORK/review-render-failure.out")" \
  'saved audit envelope is missing required field `version`' \
  "review.sh surfaces saved-render stderr"
assert_not_contains "$ACTION_TYPED_OUT" "fallow dead-code " "malformed saved artifacts do not trigger direct-analysis fallback"

# #2675: the advisory and the gate row are rendered by the CLI, so the action's
# job is to carry them to the surfaces people read. comment.sh writes the fresh
# decision and publishes its path before posting; check-run.sh reuses that
# verified decision (even when comment posting fails) and posts the Check Run.
ACTION_BASELINE_LOG="$ACTION_TYPED_WORK/baseline-comment.log"
ACTION_BASELINE_OUT="$ACTION_TYPED_WORK/baseline-comment.outputs"
: > "$ACTION_BASELINE_LOG"
: > "$ACTION_BASELINE_OUT"
(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_BASELINE_LOG" \
    MOCK_BASELINE_ADVISORY="1" \
    MOCK_POST_COMMENT_FAIL="1" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    GITHUB_OUTPUT="$ACTION_BASELINE_OUT" \
    FALLOW_COMMAND="dead-code" \
    bash "$SCRIPTS_DIR/comment.sh" > /dev/null
  BASELINE_DECISION_OUT=$(awk -F= '/^decision_file=/{v=$2} END{print v}' "$ACTION_BASELINE_OUT")
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_BASELINE_LOG" \
    MOCK_BASELINE_ADVISORY="1" \
    GH_TOKEN="test" \
    EVENT_NAME="pull_request" \
    GH_REPO="owner/repo" \
    PR_HEAD_SHA="head456" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_PRE_RENDERED_DECISION="$BASELINE_DECISION_OUT" \
    bash "$SCRIPTS_DIR/check-run.sh" > /dev/null
)
ACTION_BASELINE_BODY=$(cat "$ACTION_TYPED_WORK/fallow-pr-comment.md")
ACTION_BASELINE_DECISION=$(cat "$ACTION_TYPED_WORK/fallow-pr-decision.json")
assert_contains "$ACTION_BASELINE_BODY" "**Baseline matched nothing.**" \
  "the posted PR comment body carries the baseline advisory"
assert_contains "$ACTION_BASELINE_BODY" "Gates: failed stale-baseline." \
  "the posted PR comment body keeps the gate inventory beside the advisory"
assert_contains "$ACTION_BASELINE_DECISION" '"id":"stale-baseline"' \
  "the decision sidecar carries the stale-baseline gate row"
assert_contains "$(cat "$ACTION_BASELINE_LOG")" \
  "ci post-check-run --provider github --decision fallow-pr-decision.json" \
  "check-run.sh reuses the fresh decision even when comment posting fails"
if [ "$(grep -c 'format pr-comment-github' "$ACTION_BASELINE_LOG")" = "1" ]; then
  pass "check-run.sh avoids re-rendering when comment.sh provided a verified decision"
else
  fail "check-run.sh avoids re-rendering when comment.sh provided a verified decision" "$(cat "$ACTION_BASELINE_LOG")"
fi

# The inline annotations step marks each finding on the diff, so the check
# run strips annotations on a copy while keeping fallow-pr-decision.json intact.
ACTION_DEDUPE_LOG="$ACTION_TYPED_WORK/dedupe-check-run.log"
: > "$ACTION_DEDUPE_LOG"
(
  cd "$ACTION_TYPED_WORK"
  rm -f fallow-pr-comment.md
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_DEDUPE_LOG" \
    MOCK_BASELINE_ADVISORY="1" \
    FALLOW_WORKFLOW_ANNOTATIONS="true" \
    GH_TOKEN="test" \
    EVENT_NAME="pull_request" \
    GH_REPO="owner/repo" \
    PR_HEAD_SHA="head456" \
    FALLOW_COMMAND="dead-code" \
    bash "$SCRIPTS_DIR/check-run.sh" > /dev/null
)
assert_contains "$(cat "$ACTION_DEDUPE_LOG")" \
  "ci post-check-run --provider github --decision fallow-check-run-decision.json" \
  "with workflow annotations on, check-run.sh posts the decision copy without annotations"
assert_contains "$(jq -c '.annotations' "$ACTION_TYPED_WORK/fallow-check-run-decision.json")" "[]" \
  "the posted check-run decision copy has no annotations"
assert_json_value "$(cat "$ACTION_TYPED_WORK/fallow-pr-decision.json")" '.annotations | length' "1" \
  "fallow-pr-decision.json preserves its original annotations for downstream steps"
assert_contains "$(jq -c '.gates' "$ACTION_TYPED_WORK/fallow-check-run-decision.json")" '"id":"stale-baseline"' \
  "the posted check-run decision keeps the gate rows"
if [ ! -e "$ACTION_TYPED_WORK/fallow-pr-comment.md" ]; then
  pass "standalone check-run.sh does not write fallow-pr-comment.md"
else
  fail "standalone check-run.sh does not write fallow-pr-comment.md" "unexpected fallow-pr-comment.md"
fi

# Disabling annotations or enabling review-comments strips check-run annotations
# too, so the Fallow check run keeps its summary and gates without adding inline
# diff annotations that duplicate review comments or ignore annotations: false.
for omit_case in \
  "annotations:false|INPUT_ANNOTATIONS=false" \
  "review-comments:true|INPUT_REVIEW_COMMENTS=true"
do
  OMIT_LABEL="${omit_case%%|*}"
  OMIT_ENV="${omit_case#*|}"
  OMIT_LOG="$ACTION_TYPED_WORK/omit-check-run-${OMIT_LABEL//:/-}.log"
  : > "$OMIT_LOG"
  (
    cd "$ACTION_TYPED_WORK"
    rm -f fallow-pr-comment.md fallow-check-run-decision.json
    env \
      PATH="$ACTION_TYPED_BIN:$PATH" \
      MOCK_LOG="$OMIT_LOG" \
      MOCK_BASELINE_ADVISORY="1" \
      FALLOW_WORKFLOW_ANNOTATIONS="false" \
      "$OMIT_ENV" \
      GH_TOKEN="test" \
      EVENT_NAME="pull_request" \
      GH_REPO="owner/repo" \
      PR_HEAD_SHA="head456" \
      FALLOW_COMMAND="dead-code" \
      bash "$SCRIPTS_DIR/check-run.sh" > /dev/null
  )
  assert_contains "$(cat "$OMIT_LOG")" \
    "ci post-check-run --provider github --decision fallow-check-run-decision.json" \
    "with ${OMIT_LABEL}, check-run.sh posts the decision copy without annotations"
  assert_contains "$(jq -c '.annotations' "$ACTION_TYPED_WORK/fallow-check-run-decision.json")" "[]" \
    "with ${OMIT_LABEL}, the posted check-run decision copy has no annotations"
  assert_json_value "$(cat "$ACTION_TYPED_WORK/fallow-pr-decision.json")" '.annotations | length' "1" \
    "with ${OMIT_LABEL}, fallow-pr-decision.json preserves its original annotations"
  assert_contains "$(jq -c '.gates' "$ACTION_TYPED_WORK/fallow-check-run-decision.json")" '"id":"stale-baseline"' \
    "with ${OMIT_LABEL}, the posted check-run decision keeps the gate rows"
done

# Stale or repo-committed decision sidecars must never spoof a check run:
# when FALLOW_PRE_RENDERED_DECISION is unset and the renderer omits a fresh
# sidecar, check-run.sh removes the seeded file and skips posting.
ACTION_STALE_LOG="$ACTION_TYPED_WORK/stale-check-run.log"
ACTION_STALE_OUT="$ACTION_TYPED_WORK/stale-check-run.out"
ACTION_STALE_GHOUT="$ACTION_TYPED_WORK/stale-check-run.outputs"
: > "$ACTION_STALE_LOG"
: > "$ACTION_STALE_GHOUT"
printf '{"schema":"fallow-pr-decision/v1","title":"Spoofed","conclusion":"success","gates":[],"annotations":[],"details":{"summary_markdown":"Spoofed","full_report_path":null,"details_url":null}}\n' \
  > "$ACTION_TYPED_WORK/fallow-pr-decision.json"
(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_STALE_LOG" \
    MOCK_SKIP_DECISION_SIDECAR="1" \
    GH_TOKEN="test" \
    EVENT_NAME="pull_request" \
    GH_REPO="owner/repo" \
    PR_HEAD_SHA="head456" \
    GITHUB_OUTPUT="$ACTION_STALE_GHOUT" \
    FALLOW_COMMAND="dead-code" \
    bash "$SCRIPTS_DIR/check-run.sh" > "$ACTION_STALE_OUT"
)
assert_not_contains "$(cat "$ACTION_STALE_LOG")" "ci post-check-run" \
  "check-run.sh refuses to post a seeded stale decision when render omits a fresh sidecar"
assert_contains "$(cat "$ACTION_STALE_OUT")" "did not write a valid PR decision surface" \
  "check-run.sh warns when render writes no decision sidecar"
if [ -z "$(awk -F= '/^decision_file=/{v=$2} END{print v}' "$ACTION_STALE_GHOUT")" ]; then
  pass "check-run.sh emits empty decision_file when no fresh decision was written"
else
  fail "check-run.sh emits empty decision_file when no fresh decision was written" "$(cat "$ACTION_STALE_GHOUT")"
fi

# comment.sh also removes a seeded stale decision before rendering.
ACTION_COMMENT_STALE_GHOUT="$ACTION_TYPED_WORK/stale-comment.outputs"
: > "$ACTION_COMMENT_STALE_GHOUT"
printf '{"schema":"fallow-pr-decision/v1","title":"Spoofed","conclusion":"success","gates":[],"annotations":[],"details":{"summary_markdown":"Spoofed","full_report_path":null,"details_url":null}}\n' \
  > "$ACTION_TYPED_WORK/fallow-pr-decision.json"
(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_STALE_LOG" \
    MOCK_SKIP_DECISION_SIDECAR="1" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    GITHUB_OUTPUT="$ACTION_COMMENT_STALE_GHOUT" \
    FALLOW_COMMAND="dead-code" \
    bash "$SCRIPTS_DIR/comment.sh" > /dev/null
)
if [ -z "$(awk -F= '/^decision_file=/{v=$2} END{print v}' "$ACTION_COMMENT_STALE_GHOUT")" ]; then
  pass "comment.sh emits empty decision_file when render writes no fresh sidecar"
else
  fail "comment.sh emits empty decision_file when render writes no fresh sidecar" "$(cat "$ACTION_COMMENT_STALE_GHOUT")"
fi

# Schema-only malformed decision sidecars must also be rejected by both
# comment.sh and check-run.sh before emitting decision_file or posting.
ACTION_MALFORMED_LOG="$ACTION_TYPED_WORK/malformed-decision.log"
ACTION_MALFORMED_GHOUT="$ACTION_TYPED_WORK/malformed-decision.outputs"
: > "$ACTION_MALFORMED_LOG"
: > "$ACTION_MALFORMED_GHOUT"
(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_MALFORMED_LOG" \
    MOCK_MALFORMED_DECISION_SIDECAR="1" \
    GH_TOKEN="test" \
    EVENT_NAME="pull_request" \
    PR_HEAD_SHA="head456" \
    GH_REPO="owner/repo" \
    GITHUB_OUTPUT="$ACTION_MALFORMED_GHOUT" \
    FALLOW_COMMAND="dead-code" \
    bash "$SCRIPTS_DIR/check-run.sh" > "$ACTION_TYPED_WORK/malformed-cr.out"
)
assert_not_contains "$(cat "$ACTION_MALFORMED_LOG")" "ci post-check-run" \
  "check-run.sh rejects a schema-only malformed decision sidecar"
if [ -z "$(awk -F= '/^decision_file=/{v=$2} END{print v}' "$ACTION_MALFORMED_GHOUT")" ]; then
  pass "check-run.sh emits empty decision_file for a schema-only malformed decision"
else
  fail "check-run.sh emits empty decision_file for a schema-only malformed decision" "$(cat "$ACTION_MALFORMED_GHOUT")"
fi

# Multiline FALLOW_SUMMARY_SCOPE must be escaped so it cannot inject a second
# GitHub workflow command in either comment.sh or check-run.sh.
BAD_SCOPE_VAL=$'bad\r\n::notice::injected'
BAD_SCOPE_COMMENT_OUT=$(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_MALFORMED_LOG" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    FALLOW_SUMMARY_SCOPE="$BAD_SCOPE_VAL" \
    FALLOW_COMMAND="dead-code" \
    bash "$SCRIPTS_DIR/comment.sh"
)
BAD_SCOPE_CR_OUT=$(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_MALFORMED_LOG" \
    GH_TOKEN="test" \
    EVENT_NAME="pull_request" \
    PR_HEAD_SHA="head456" \
    GH_REPO="owner/repo" \
    FALLOW_SUMMARY_SCOPE="$BAD_SCOPE_VAL" \
    FALLOW_COMMAND="dead-code" \
    bash "$SCRIPTS_DIR/check-run.sh"
)
assert_contains "$BAD_SCOPE_COMMENT_OUT" "%0D%0A::notice::injected" \
  "comment.sh escapes CR/LF in unsupported FALLOW_SUMMARY_SCOPE warnings"
if printf '%s\n' "$BAD_SCOPE_COMMENT_OUT" | grep -q '^::notice::injected$'; then
  fail "comment.sh blocks injected workflow commands from FALLOW_SUMMARY_SCOPE" "$BAD_SCOPE_COMMENT_OUT"
else
  pass "comment.sh blocks injected workflow commands from FALLOW_SUMMARY_SCOPE"
fi
assert_contains "$BAD_SCOPE_CR_OUT" "%0D%0A::notice::injected" \
  "check-run.sh escapes CR/LF in unsupported FALLOW_SUMMARY_SCOPE warnings"
if printf '%s\n' "$BAD_SCOPE_CR_OUT" | grep -q '^::notice::injected$'; then
  fail "check-run.sh blocks injected workflow commands from FALLOW_SUMMARY_SCOPE" "$BAD_SCOPE_CR_OUT"
else
  pass "check-run.sh blocks injected workflow commands from FALLOW_SUMMARY_SCOPE"
fi

# Event allowlist and SHA selection: merge_group uses MERGE_GROUP_HEAD_SHA,
# push uses GITHUB_SHA, and pull_request_target is skipped without posting
# (even when fallback GITHUB_SHA is populated).
ACTION_MG_LOG="$ACTION_TYPED_WORK/mg-check-run.log"
ACTION_PRT_LOG="$ACTION_TYPED_WORK/prt-check-run.log"
: > "$ACTION_MG_LOG"
: > "$ACTION_PRT_LOG"
(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_MG_LOG" \
    GH_TOKEN="test" \
    EVENT_NAME="merge_group" \
    MERGE_GROUP_HEAD_SHA="mghead999" \
    GITHUB_SHA="fallback111" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="audit" \
    bash "$SCRIPTS_DIR/check-run.sh" > /dev/null
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_MG_LOG" \
    GH_TOKEN="test" \
    EVENT_NAME="push" \
    PR_HEAD_SHA="ignored_pr_sha" \
    GITHUB_SHA="pushsha777" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="audit" \
    bash "$SCRIPTS_DIR/check-run.sh" > /dev/null
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_PRT_LOG" \
    GH_TOKEN="test" \
    EVENT_NAME="pull_request_target" \
    PR_HEAD_SHA="forksha555" \
    GITHUB_SHA="basesha666" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="audit" \
    bash "$SCRIPTS_DIR/check-run.sh" > "$ACTION_TYPED_WORK/prt-check-run.out"
)
assert_contains "$(cat "$ACTION_MG_LOG")" "--head-sha mghead999" \
  "check-run.sh posts against MERGE_GROUP_HEAD_SHA on merge_group"
assert_contains "$(cat "$ACTION_MG_LOG")" "--head-sha pushsha777" \
  "check-run.sh posts against GITHUB_SHA on push and ignores PR_HEAD_SHA"
assert_not_contains "$(cat "$ACTION_PRT_LOG")" "ci post-check-run" \
  "check-run.sh skips pull_request_target without posting under any SHA"
assert_contains "$(cat "$ACTION_TYPED_WORK/prt-check-run.out")" "not eligible for check-run publication" \
  "check-run.sh warns when skipping pull_request_target"

# Missing token or denied Checks API call warns cleanly and exits 0.
ACTION_CR_ERR_OUT="$ACTION_TYPED_WORK/cr-err.out"
(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_MG_LOG" \
    MOCK_POST_CHECK_RUN_FAIL="1" \
    GH_TOKEN="test" \
    EVENT_NAME="pull_request" \
    PR_HEAD_SHA="head456" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="audit" \
    bash "$SCRIPTS_DIR/check-run.sh" > "$ACTION_CR_ERR_OUT"
)
if [ "$?" -eq 0 ]; then
  pass "check-run.sh exits 0 on denied Checks API post"
else
  fail "check-run.sh exits 0 on denied Checks API post" "non-zero exit"
fi
(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_MG_LOG" \
    GH_TOKEN="" \
    EVENT_NAME="pull_request" \
    PR_HEAD_SHA="head456" \
    GH_REPO="owner/repo" \
    FALLOW_COMMAND="audit" \
    bash "$SCRIPTS_DIR/check-run.sh" > "$ACTION_TYPED_WORK/cr-notoken.out"
)
if [ "$?" -eq 0 ]; then
  pass "check-run.sh exits 0 when GH_TOKEN is empty"
else
  fail "check-run.sh exits 0 when GH_TOKEN is empty" "non-zero exit"
fi
assert_contains "$(cat "$ACTION_CR_ERR_OUT")" \
  "::warning::Failed to post Fallow check run: 403 Resource not accessible by integration" \
  "check-run.sh surfaces escaped API error message on denied post"
assert_not_contains "$(cat "$ACTION_CR_ERR_OUT")" "::error::injected" \
  "check-run.sh escapes newlines in check-run error messages"
assert_contains "$(cat "$ACTION_TYPED_WORK/cr-notoken.out")" "no GitHub token is available" \
  "check-run.sh warns cleanly when GH_TOKEN is empty"

# Invalid check-run values fail fast with exit 2 in install.sh and check-run.sh.
for bad_cr in "" "TRUE" "yes"; do
  BAD_INSTALL_OUT=$(INPUT_CHECK_RUN="$bad_cr" FALLOW_INSTALL_DRY_RUN="true" bash "$SCRIPTS_DIR/install.sh" 2>&1)
  BAD_INSTALL_EXIT=$?
  BAD_CR_OUT=$(INPUT_CHECK_RUN="$bad_cr" GH_REPO="owner/repo" EVENT_NAME="pull_request" bash "$SCRIPTS_DIR/check-run.sh" 2>&1)
  BAD_CR_EXIT=$?
  if [ "$BAD_INSTALL_EXIT" = "2" ]; then
    pass "install.sh rejects invalid check-run '${bad_cr}' with exit 2"
  else
    fail "install.sh rejects invalid check-run '${bad_cr}' with exit 2" "got exit $BAD_INSTALL_EXIT: $BAD_INSTALL_OUT"
  fi
  assert_contains "$BAD_INSTALL_OUT" "::error::Invalid 'check-run' input. Use 'auto', 'true', or 'false'." \
    "install.sh prints fixed error for invalid check-run '${bad_cr}'"
  if [ "$BAD_CR_EXIT" = "2" ]; then
    pass "check-run.sh rejects invalid check-run '${bad_cr}' with exit 2"
  else
    fail "check-run.sh rejects invalid check-run '${bad_cr}' with exit 2" "got exit $BAD_CR_EXIT: $BAD_CR_OUT"
  fi
  assert_contains "$BAD_CR_OUT" "::error::Invalid 'check-run' input. Use 'auto', 'true', or 'false'." \
    "check-run.sh prints fixed error for invalid check-run '${bad_cr}'"
done
: > "$ACTION_TYPED_LOG"
(
  cd "$ACTION_TYPED_WORK"
  PATH="$ACTION_TYPED_BIN:$PATH" \
    MOCK_LOG="$ACTION_TYPED_LOG" \
    FALLOW_BIN="$ACTION_TYPED_BIN/fallow" \
    FALLOW_COMMAND="dead-code" \
    INPUT_ROOT="packages/app" \
    MAX_ANNOTATIONS="5" \
    FALLOW_RESULTS_FILE="$ACTION_TYPED_WORK/fallow-results.json" \
    FALLOW_RENDER_PATH_PREFIX_SET="1" \
    FALLOW_RENDER_PATH_PREFIX="custom/base" \
    bash "$SCRIPTS_DIR/annotate.sh" > /dev/null

    MOCK_LOG="$ACTION_TYPED_LOG" \
    FALLOW_BIN="$ACTION_TYPED_BIN/fallow" \
    FALLOW_COMMAND="dead-code" \
    INPUT_ROOT="packages/app" \
    GITHUB_STEP_SUMMARY="$ACTION_TYPED_WORK/summary.md" \
    FALLOW_RESULTS_FILE="$ACTION_TYPED_WORK/fallow-results.json" \
    FALLOW_RENDER_PATH_PREFIX_SET="1" \
    FALLOW_RENDER_PATH_PREFIX="custom/base" \
    bash "$SCRIPTS_DIR/summary.sh" > /dev/null
)
ACTION_NATIVE_OUT=$(cat "$ACTION_TYPED_LOG")

# The stderr of a failed render and a bad limit cannot start a workflow command.
for script in annotate summary; do
  ACTION_REPLAY_OUT=$(cd "$ACTION_TYPED_WORK" && PATH="$ACTION_TYPED_BIN:$PATH" MOCK_LOG=/dev/null FALLOW_BIN="$ACTION_TYPED_BIN/fallow" \
    MOCK_RENDER_FAILURE=1 MOCK_RENDER_STDERR=$'::error::injected\r##[error]x' \
    FALLOW_COMMAND=dead-code GITHUB_STEP_SUMMARY=/dev/null MAX_ANNOTATIONS=$'0\n::error::injected' \
    FALLOW_RESULTS_FILE="$ACTION_TYPED_WORK/fallow-results.json" \
    bash "$SCRIPTS_DIR/$script.sh" 2>&1)
  if grep -q '^::error::injected' <<< "$ACTION_REPLAY_OUT"; then
    fail "$script.sh keeps render stderr out of workflow commands" "$ACTION_REPLAY_OUT"
  else
    pass "$script.sh keeps render stderr out of workflow commands"
  fi
  assert_contains "$ACTION_REPLAY_OUT" "fallow: ::error::injected" "$script.sh shows the render stderr"
  assert_contains "$ACTION_REPLAY_OUT" "::stop-commands::" "$script.sh pauses workflow commands for the render stderr"
done
ACTION_LIMIT_OUT=$(cd "$ACTION_TYPED_WORK" && PATH="$ACTION_TYPED_BIN:$PATH" MOCK_LOG=/dev/null FALLOW_BIN="$ACTION_TYPED_BIN/fallow" \
  FALLOW_COMMAND=dead-code MAX_ANNOTATIONS=0 FALLOW_RESULTS_FILE="$ACTION_TYPED_WORK/fallow-results.json" \
  bash "$SCRIPTS_DIR/annotate.sh" 2>&1)
assert_contains "$ACTION_LIMIT_OUT" "max-annotations must be a positive integer, got: 0. Using default: 50" \
  "annotate.sh uses the default for a zero limit"
ACTION_LIMIT_OUT=$(cd "$ACTION_TYPED_WORK" && PATH="$ACTION_TYPED_BIN:$PATH" MOCK_LOG=/dev/null FALLOW_BIN="$ACTION_TYPED_BIN/fallow" \
  GH_TOKEN=test PR_NUMBER=123 GH_REPO=owner/repo FALLOW_COMMAND=dead-code \
  MAX_COMMENTS=$'0%\n::error::injected' bash "$SCRIPTS_DIR/review.sh" 2>&1)
assert_contains "$ACTION_LIMIT_OUT" "max-comments must be a positive integer, got: 0%25%0A::error::injected. Using default: 50" \
  "review.sh escapes a bad limit"
assert_contains "$ACTION_NATIVE_OUT" "--root packages/app --format github-annotations --report-path-prefix custom/base" "annotation saved renderer preserves root and path prefix"
assert_contains "$ACTION_NATIVE_OUT" "--root packages/app --format github-summary --report-path-prefix custom/base" "summary saved renderer preserves root and path prefix"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "FALLOW_PR_COMMENT_ENVELOPE_FILE" "comment.sh asks fallow for typed PR comment envelope"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "FALLOW_PR_DECISION_FILE" "comment.sh asks fallow for typed PR decision sidecar"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "FALLOW_PR_DETAILS_FILE" "comment.sh asks fallow for typed PR details artifact"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "--envelope" "comment.sh passes typed PR comment envelope when present"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "apply_errors" "review.sh checks reconcile apply errors"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "apply_hint" "review.sh emits reconcile apply hint"
# The runner rejects a manifest that is not valid YAML before any step runs, and the
# substring assertions below cannot see that: an apostrophe inside a single-quoted
# description is enough. Ruby ships with macOS and with the hosted Linux runners.
if command -v ruby > /dev/null 2>&1; then
  if ruby -ryaml -e 'YAML.load_file(ARGV[0]).fetch("outputs")' "$DIR/../../action.yml" > /dev/null 2>&1; then
    pass "action.yml parses as YAML"
  else
    fail "action.yml parses as YAML" "the manifest does not load; check the quoting of the last edited description"
  fi
else
  echo "  - action.yml parse check skipped: ruby is not installed"
fi
assert_contains "$(cat "$DIR/../../action.yml")" "review-guidance:" "action.yml exposes review-guidance input"
assert_contains "$(cat "$DIR/../../action.yml")" "FALLOW_REVIEW_GUIDANCE: \${{ inputs.review-guidance }}" "action.yml maps review-guidance to env"
assert_contains "$(cat "$DIR/../../action.yml")" "review-id:" "action.yml exposes review-id input"
assert_contains "$(cat "$DIR/../../action.yml")" "FALLOW_REVIEW_ID: \${{ inputs.review-id }}" "action.yml maps review-id to env"
assert_contains "$(cat "$DIR/../../action.yml")" "summary-scope:" "action.yml exposes summary-scope input"
assert_contains "$(cat "$DIR/../../action.yml")" "FALLOW_SUMMARY_SCOPE: \${{ inputs.summary-scope }}" "action.yml maps summary-scope to comment env"
assert_contains "$(cat "$DIR/../../action.yml")" "comment-layout:" "action.yml exposes comment-layout input"
assert_contains "$(cat "$DIR/../../action.yml")" "FALLOW_PR_COMMENT_LAYOUT: \${{ inputs.comment-layout }}" "action.yml maps comment-layout to comment env"
assert_contains "$(cat "$DIR/../../action.yml")" "FALLOW_ARTIFACTS_DIR: \${{ inputs.artifacts-dir }}" "action.yml maps artifacts dir to typed scripts"
assert_contains "$(cat "$DIR/../../action.yml")" "PR_HEAD_SHA: \${{ github.event.pull_request.head.sha }}" "action.yml maps PR head SHA for native Check Runs"
assert_contains "$(cat "$DIR/../../action.yml")" "MERGE_GROUP_HEAD_SHA: \${{ github.event.merge_group.head_sha }}" "action.yml maps merge_group head SHA for native Check Runs"
assert_contains "$(cat "$DIR/../../action.yml")" "MERGE_GROUP_BASE_SHA: \${{ github.event.merge_group.base_sha }}" "action.yml maps merge_group base SHA for auto-changed-since"
assert_contains "$(grep -A3 '^  check-run:' "$DIR/../../action.yml")" "default: 'auto'" "action.yml: check-run defaults to auto"
CHECK_RUN_STEP=$(sed -n '/name: Post check run/,/run: bash/p' "$DIR/../../action.yml")
assert_contains "$CHECK_RUN_STEP" "inputs.check-run != 'false'" "action.yml: Post check run respects check-run: false"
assert_contains "$CHECK_RUN_STEP" "inputs.check-run == 'true'" "action.yml: Post check run supports standalone check-run: true"
assert_contains "$CHECK_RUN_STEP" "inputs.check-run == 'auto'" "action.yml: Post check run preserves check-run: auto with comment"
assert_contains "$CHECK_RUN_STEP" "github.event_name == 'merge_group'" "action.yml: Post check run allowlists merge_group"
assert_not_contains "$CHECK_RUN_STEP" "pull_request_target" "action.yml: Post check run excludes pull_request_target"
assert_contains "$CHECK_RUN_STEP" "inputs.command != 'fix'" "action.yml: Post check run skips fix"
assert_contains "$CHECK_RUN_STEP" "inputs.command != 'security'" "action.yml: Post check run skips security"
assert_contains "$CHECK_RUN_STEP" "INPUT_ANNOTATIONS: \${{ inputs.annotations }}" "action.yml: Post check run passes annotations input"
assert_contains "$CHECK_RUN_STEP" "INPUT_REVIEW_COMMENTS: \${{ inputs.review-comments }}" "action.yml: Post check run passes review-comments input"
assert_contains "$(cat "$DIR/../../crates/connect/src/ci.rs")" "with_rate_limit_retry(\"GitHub\"" "Rust CI adapter wraps GitHub API calls with retry"
assert_contains "$(cat "$DIR/../../crates/connect/src/ci.rs")" "rate-limited" "Rust CI adapter reports GitHub rate-limit retries"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "Unsupported FALLOW_SUMMARY_SCOPE" "comment.sh warns on invalid summary scope"
assert_not_contains "$(cat "$SCRIPTS_DIR/review.sh")" "FALLOW_SUMMARY_SCOPE" "review.sh does not consume summary scope"
if sed -n '/name: Post review comments/,/run: bash/p' "$DIR/../../action.yml" | /usr/bin/grep -q "FALLOW_SUMMARY_SCOPE"; then
  fail "Post review comments action env excludes FALLOW_SUMMARY_SCOPE" "summary scope must not affect inline review comments"
else
  pass "Post review comments action env excludes FALLOW_SUMMARY_SCOPE"
fi
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "fallow ci post-review" "review.sh delegates retryable provider work to Rust"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "RESOLUTION_NOUN" "review.sh logs and pluralizes reconciliation reply counts"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "THREAD_NOUN" "review.sh logs and pluralizes resolved-thread counts"
assert_not_contains "$(cat "$SCRIPTS_DIR/review.sh")" "--input -" "review.sh does not retry with consumed stdin"
if sed -n '/name: Post review comments/,/run: bash/p' "$DIR/../../action.yml" | /usr/bin/grep -q "steps.analyze.outputs.findings != '0'"; then
  fail "Post review comments action condition" "must run on zero-issue analyses so stale inline review threads can be resolved"
else
  pass "Post review comments action condition runs on zero-issue analyses"
fi
rm -rf "$ACTION_TYPED_WORK"

# =========================================================================
# API failure handling: changed-files marker + dedup-lookup abort
# =========================================================================
# Covers issue #470: silent gh api failures must surface as both a
# structured GITHUB_OUTPUT marker AND a stderr ::warning::, never as
# unscoped analysis or duplicate PR comments.

echo ""
echo "=== API failure handling (issue #470) ==="

API_FAIL_WORK=$(mktemp -d)
API_FAIL_BIN="$API_FAIL_WORK/bin"
mkdir -p "$API_FAIL_BIN"
SCRIPTS_DIR="$DIR/../scripts"

# The changed_files_unavailable cases are in scope.sh.
API_FAIL_OUTPUT="$API_FAIL_WORK/github_output"

# --- Test 3-5: review.sh dedup-lookup failure paths ---
# Shared mock harness: fallow renders the typed envelope; gh fails on the
# pulls/.../comments paginate (multi-comment dedup endpoint) and on the
# issues/.../comments paginate (summary-only dedup endpoint), but succeeds
# on every other gh api call (POST to reviews / comments / reconcile).

api_fail_review_run() {
  local label=$1
  local exit_status_var=$2
  local output_var=$3
  local stderr_var=$4
  local mock_zero=$5     # "1" for summary-only path, empty for multi-comment
  local fail_mode=$6     # "5xx" or "4xx"
  local stderr_msg
  case "$fail_mode" in
    5xx) stderr_msg="HTTP 502: Bad Gateway (api.github.com)" ;;
    4xx) stderr_msg="HTTP 403: Forbidden (api.github.com)" ;;
    *)   stderr_msg="HTTP 502: Bad Gateway" ;;
  esac
  cat > "$API_FAIL_BIN/gh" <<SH
#!/usr/bin/env bash
printf 'gh %s\n' "\$*" >> "\$MOCK_LOG"
if [ "\${1:-}" = "api" ]; then
  if printf '%s\n' "\$*" | grep -q -- '--paginate' && printf '%s\n' "\$*" | grep -qE 'pulls/[0-9]+/comments|issues/[0-9]+/comments'; then
    echo "gh: ${stderr_msg}" >&2
    exit 1
  fi
  exit 0
fi
SH
  chmod +x "$API_FAIL_BIN/gh"

  cat > "$API_FAIL_BIN/fallow" <<'SH'
#!/usr/bin/env bash
printf 'fallow %s\n' "$*" >> "$MOCK_LOG"
if [ "${1:-}" = "ci" ]; then
  if [ "${2:-}" = "post-review" ]; then
    printf '{"action":"post_review","comments_posted":1,"apply_errors":[],"post_errors":[]}\n'
  else
    printf '{"schema":"fallow-review-reconcile/v1","stale":[]}\n'
  fi
  exit 0
fi
format=""
previous=""
for arg in "$@"; do
  if [ "$previous" = "--format" ]; then
    format="$arg"; break
  fi
  previous="$arg"
done
if [ "$format" = "review-github" ]; then
  if [ "${MOCK_ZERO_REVIEW:-}" = "1" ]; then
    cat <<'JSON'
{"event":"COMMENT","body":"### Fallow smoke\n\n<!-- fallow-review -->","comments":[],"meta":{"schema":"fallow-review-envelope/v1","provider":"github"}}
JSON
  else
    cat <<'JSON'
{"event":"COMMENT","body":"### Fallow smoke\n\n<!-- fallow-review -->","comments":[{"path":"src/a.ts","line":1,"side":"RIGHT","body":"**warn** `fallow/smoke`: smoke\n\n<!-- fallow-fingerprint: abc -->","fingerprint":"abc"}],"meta":{"schema":"fallow-review-envelope/v1","provider":"github"}}
JSON
  fi
fi
SH
  chmod +x "$API_FAIL_BIN/fallow"

  : > "$API_FAIL_OUTPUT"
  : > "$API_FAIL_WORK/mock.log"
  printf '{"kind":"dead-code","schema_version":9}\n' > "$API_FAIL_WORK/fallow-results.json"
  local _stderr _status
  _stderr=$(cd "$API_FAIL_WORK" \
    && PATH="$API_FAIL_BIN:$PATH" \
    MOCK_LOG="$API_FAIL_WORK/mock.log" \
    MOCK_ZERO_REVIEW="$mock_zero" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    GITHUB_OUTPUT="$API_FAIL_OUTPUT" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    FALLOW_API_RETRIES=1 \
    FALLOW_API_RETRY_DELAY=0 \
    bash "$SCRIPTS_DIR/review.sh" 2>&1 1>/dev/null)
  _status=$?
  printf -v "$exit_status_var" '%s' "$_status"
  printf -v "$output_var" '%s' "$(cat "$API_FAIL_OUTPUT")"
  printf -v "$stderr_var" '%s' "$_stderr"
}

# Test 3: review.sh delegates provider posting and dedup to Rust.
api_fail_review_run "multi-5xx" R3_STATUS R3_OUTPUT R3_STDERR "" "5xx"
[ "$R3_STATUS" -eq 0 ] && pass "review.sh: Rust-delegated review post exits 0" \
  || fail "review.sh: Rust-delegated review post exits 0" "got $R3_STATUS"
assert_contains "$R3_OUTPUT" "post_skipped_reason=none" \
  "review.sh: initializes post skip marker while Rust owns dedup policy"
assert_contains "$R3_OUTPUT" "dedup_lookup_failed=false" \
  "review.sh: initializes dedup lookup marker while Rust owns dedup policy"
assert_contains "$(cat "$API_FAIL_WORK/mock.log")" "fallow ci post-review --provider github" \
  "review.sh: delegates provider review posting to Rust"
if cat "$API_FAIL_WORK/mock.log" 2>/dev/null | /usr/bin/grep -q "gh api"; then
  fail "review.sh: does not call gh api for review posting" "$(cat "$API_FAIL_WORK/mock.log")"
else
  pass "review.sh: does not call gh api for review posting"
fi

# Test 4: retry-exhausted 429 behavior now lives in the Rust post-review
# command; the shell wrapper should still delegate and stay non-fatal.
cat > "$API_FAIL_BIN/gh" <<'SH'
#!/usr/bin/env bash
printf 'gh %s\n' "$*" >> "$MOCK_LOG"
if [ "${1:-}" = "api" ]; then
  if printf '%s\n' "$*" | grep -q -- '--paginate' && printf '%s\n' "$*" | grep -qE 'pulls/[0-9]+/comments'; then
    echo "gh: HTTP 429: API rate limit exceeded (api.github.com)" >&2
    exit 1
  fi
  exit 0
fi
SH
chmod +x "$API_FAIL_BIN/gh"
write_fallow_review_mock_inline() { :; }
cat > "$API_FAIL_BIN/fallow" <<'SH'
#!/usr/bin/env bash
printf 'fallow %s\n' "$*" >> "$MOCK_LOG"
if [ "${1:-}" = "ci" ]; then
  if [ "${2:-}" = "post-review" ]; then
    printf '{"action":"post_review","comments_posted":1,"apply_errors":[],"post_errors":[]}\n'
  else
    printf '{"schema":"fallow-review-reconcile/v1","stale":[]}\n'
  fi
  exit 0
fi
format=""; previous=""
for arg in "$@"; do
  if [ "$previous" = "--format" ]; then format="$arg"; break; fi
  previous="$arg"
done
if [ "$format" = "review-github" ]; then
  cat <<'JSON'
{"event":"COMMENT","body":"### Fallow smoke\n\n<!-- fallow-review -->","comments":[{"path":"src/a.ts","line":1,"side":"RIGHT","body":"**warn** `fallow/smoke`: smoke\n\n<!-- fallow-fingerprint: abc -->","fingerprint":"abc"}],"meta":{"schema":"fallow-review-envelope/v1","provider":"github"}}
JSON
fi
SH
chmod +x "$API_FAIL_BIN/fallow"

: > "$API_FAIL_OUTPUT"
: > "$API_FAIL_WORK/mock.log"
R5B_STDERR=$(cd "$API_FAIL_WORK" \
  && PATH="$API_FAIL_BIN:$PATH" \
  MOCK_LOG="$API_FAIL_WORK/mock.log" \
  GH_TOKEN=test PR_NUMBER=123 GH_REPO=owner/repo \
  GITHUB_OUTPUT="$API_FAIL_OUTPUT" \
  FALLOW_COMMAND=dead-code FALLOW_ROOT=. MAX_COMMENTS=5 \
  FALLOW_API_RETRIES=1 FALLOW_API_RETRY_DELAY=0 \
  bash "$SCRIPTS_DIR/review.sh" 2>&1 1>/dev/null)
R5B_STATUS=$?
[ "$R5B_STATUS" -eq 0 ] \
  && pass "review.sh: retry-exhausted 429 remains non-fatal in shell wrapper" \
  || fail "review.sh: retry-exhausted 429 remains non-fatal in shell wrapper" "got $R5B_STATUS"
assert_contains "$(cat "$API_FAIL_WORK/mock.log")" "fallow ci post-review --provider github" \
  "review.sh: 429 path still delegates review posting to Rust"

# Test 6: comment.sh delegates sticky summary posting to the Rust adapter
cat > "$API_FAIL_BIN/gh" <<'SH'
#!/usr/bin/env bash
printf 'gh %s\n' "$*" >> "$MOCK_LOG"
if [ "${1:-}" = "pr" ] && [ "${2:-}" = "diff" ]; then
  printf 'diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -0,0 +1 @@\n+export const a = 1;\n'
  exit 0
fi
if [ "${1:-}" = "api" ]; then
  echo "gh api should not be called by comment.sh summary posting" >&2
  exit 1
fi
SH
chmod +x "$API_FAIL_BIN/gh"

cat > "$API_FAIL_BIN/fallow" <<'SH'
#!/usr/bin/env bash
printf 'fallow %s\n' "$*" >> "$MOCK_LOG"
if [ "${1:-}" = "ci" ] && [ "${2:-}" = "post-pr-comment" ]; then
  printf '{"action":"create","marker_id":"fallow-results","body":"smoke"}\n'
  exit 0
fi
format=""; previous=""
for arg in "$@"; do
  if [ "$previous" = "--format" ]; then format="$arg"; break; fi
  previous="$arg"
done
if [ "$format" = "pr-comment-github" ]; then
  cat <<'BODY'
<!-- fallow-id: fallow-results -->
### Fallow smoke

Generated by fallow.
BODY
fi
SH
chmod +x "$API_FAIL_BIN/fallow"

: > "$API_FAIL_OUTPUT"
: > "$API_FAIL_WORK/mock.log"
C6_STDERR=$(cd "$API_FAIL_WORK" \
  && PATH="$API_FAIL_BIN:$PATH" \
  MOCK_LOG="$API_FAIL_WORK/mock.log" \
  GH_TOKEN="test" \
  PR_NUMBER="123" \
  GH_REPO="owner/repo" \
  GITHUB_OUTPUT="$API_FAIL_OUTPUT" \
  FALLOW_COMMAND="dead-code" \
  FALLOW_API_RETRIES=1 \
  FALLOW_API_RETRY_DELAY=0 \
  bash "$SCRIPTS_DIR/comment.sh" 2>&1 1>/dev/null) || true

assert_contains "$(cat "$API_FAIL_OUTPUT")" "dedup_lookup_failed=false" \
  "comment.sh: initializes dedup lookup marker"
assert_contains "$(cat "$API_FAIL_WORK/mock.log")" "fallow ci post-pr-comment --provider github" \
  "comment.sh: delegates summary posting to Rust"
if /usr/bin/grep -q "gh api" "$API_FAIL_WORK/mock.log"; then
  fail "comment.sh: does not call gh api for summary posting" \
    "$(cat "$API_FAIL_WORK/mock.log")"
else
  pass "comment.sh: does not call gh api for summary posting"
fi

# A failed lookup of the existing comments makes the Rust post command exit
# with the FALLOW_CI_DEDUP_LOOKUP_FAILED error code. Both steps then report
# the failed lookup through their outputs.
cat > "$API_FAIL_BIN/fallow" <<'SH'
#!/usr/bin/env bash
printf 'fallow %s\n' "$*" >> "$MOCK_LOG"
if [ "${1:-}" = "ci" ]; then
  case "${2:-}" in
    post-pr-comment|post-review)
      printf '{"error":true,"message":"GitHub request failed: HTTP 502","exit_code":7,"code":"FALLOW_CI_DEDUP_LOOKUP_FAILED"}\n'
      exit 7
      ;;
  esac
  exit 0
fi
format=""; previous=""
for arg in "$@"; do
  if [ "$previous" = "--format" ]; then format="$arg"; break; fi
  previous="$arg"
done
case "$format" in
  pr-comment-github)
    printf '<!-- fallow-id: fallow-results -->\n### Fallow smoke\n\nGenerated by fallow.\n'
    ;;
  review-github)
    printf '%s\n' '{"event":"COMMENT","body":"### Fallow smoke\n\n<!-- fallow-review -->","comments":[],"meta":{"schema":"fallow-review-envelope/v1","provider":"github"}}'
    ;;
esac
SH
chmod +x "$API_FAIL_BIN/fallow"

for step in comment review; do
  : > "$API_FAIL_OUTPUT"
  : > "$API_FAIL_WORK/mock.log"
  LOOKUP_OUT=$(cd "$API_FAIL_WORK" \
    && PATH="$API_FAIL_BIN:$PATH" \
    MOCK_LOG="$API_FAIL_WORK/mock.log" \
    GH_TOKEN="test" \
    PR_NUMBER="123" \
    GH_REPO="owner/repo" \
    GITHUB_OUTPUT="$API_FAIL_OUTPUT" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_ROOT="." \
    bash "$SCRIPTS_DIR/${step}.sh" 2>&1)
  LOOKUP_STATUS=$?
  [ "$LOOKUP_STATUS" -eq 0 ] && pass "${step}.sh: a failed lookup exits 0" \
    || fail "${step}.sh: a failed lookup exits 0" "got $LOOKUP_STATUS"
  assert_contains "$(tail -n 1 "$API_FAIL_OUTPUT")" "dedup_lookup_failed=true" \
    "${step}.sh: a failed lookup sets dedup_lookup_failed=true"
  assert_contains "$(cat "$API_FAIL_WORK/mock.log")" "--format json" \
    "${step}.sh: asks the post command for a JSON error document"
  assert_contains "$LOOKUP_OUT" "could not read the existing" \
    "${step}.sh: a failed lookup explains the skipped post"
done
assert_contains "$(cat "$API_FAIL_OUTPUT")" "post_skipped_reason=pagination_failure" \
  "review.sh: a failed lookup sets post_skipped_reason=pagination_failure"

rm -rf "$API_FAIL_WORK"

# --- Code Scanning availability gate (check-code-scanning.sh) ---

echo ""
echo "=== Code Scanning gate ==="

CSCRIPT="$DIR/../scripts/check-code-scanning.sh"
GATE_DIR=$(mktemp -d)
GATE_BIN="$GATE_DIR/bin"
mkdir -p "$GATE_BIN"

# Parameterized gh mock. MOCK_VISIBILITY sets the repos/{repo} --jq .visibility
# response; empty simulates a failed metadata read (gh exits non-zero).
# MOCK_ALERTS_EXIT sets the code-scanning/alerts probe exit code (0 = available).
cat > "$GATE_BIN/gh" <<'SH'
#!/usr/bin/env bash
case "$*" in
  *"code-scanning/alerts"*)
    exit "${MOCK_ALERTS_EXIT:-1}"
    ;;
  *"--jq"*".visibility"*)
    if [ -n "${MOCK_VISIBILITY:-}" ]; then
      printf '%s\n' "$MOCK_VISIBILITY"
      exit 0
    fi
    exit 1
    ;;
esac
exit 1
SH
chmod +x "$GATE_BIN/gh"

GATE_OUT=""
GATE_LOG=""
run_gate() {
  # $1 = visibility value (empty simulates read failure), $2 = alerts probe exit code
  local out_file
  out_file=$(mktemp)
  GATE_LOG=$(PATH="$GATE_BIN:$PATH" GH_REPO="acme/web" GITHUB_OUTPUT="$out_file" \
    MOCK_VISIBILITY="$1" MOCK_ALERTS_EXIT="$2" \
    bash "$CSCRIPT" 2>&1)
  GATE_OUT=$(cat "$out_file")
  rm -f "$out_file"
}

# Case 1: public repo is available even when the alerts probe would fail
# (the first upload initializes Code Scanning; this is the issue #817 fix).
run_gate "public" 1
assert_contains "$GATE_OUT" "available=true" "gate: public repo is available"
assert_not_contains "$GATE_LOG" "::warning::" "gate: public repo emits no skip warning"

# Case 2: private repo with GHAS (alerts probe succeeds) is available.
run_gate "private" 0
assert_contains "$GATE_OUT" "available=true" "gate: private repo with GHAS is available"
assert_not_contains "$GATE_LOG" "::warning::" "gate: private repo with GHAS emits no warning"

# Case 3: private repo without GHAS (alerts probe fails) skips with a warning.
run_gate "private" 1
assert_contains "$GATE_OUT" "available=false" "gate: private repo without GHAS is unavailable"
assert_contains "$GATE_LOG" "::warning::" "gate: private repo without GHAS warns"
assert_contains "$GATE_LOG" "private or internal repository" "gate: warning names private or internal repos"
# The step runs only when the sarif input is true, and analyze.sh builds SARIF
# from that input with any format. So only sarif: false stops the warning.
assert_contains "$GATE_LOG" "To stop this warning, set sarif: false." "gate: warning names the sarif input that stops it"
assert_not_contains "$GATE_LOG" "format: json" "gate: warning does not advise a format change"

# Case 4: internal (enterprise) repo with GHAS is available via the probe.
# This is the row the rejected `.private == false` approach would have broken.
run_gate "internal" 0
assert_contains "$GATE_OUT" "available=true" "gate: internal repo with GHAS is available"
assert_not_contains "$GATE_LOG" "::warning::" "gate: internal repo with GHAS emits no warning"

# Case 5: internal repo without GHAS skips with a warning; no fallback debug note
# (visibility was read successfully, so this is the intended probe, not a fallback).
run_gate "internal" 1
assert_contains "$GATE_OUT" "available=false" "gate: internal repo without GHAS is unavailable"
assert_contains "$GATE_LOG" "::warning::" "gate: internal repo without GHAS warns"
assert_contains "$GATE_LOG" "private or internal repository" "gate: internal warning names private or internal repos"
assert_not_contains "$GATE_LOG" "::debug::" "gate: internal repo emits no fallback debug note"

# Case 6: visibility read fails (empty) but the probe succeeds -> available via fallback.
run_gate "" 0
assert_contains "$GATE_OUT" "available=true" "gate: unreadable visibility falls back to probe (available)"
assert_contains "$GATE_LOG" "::debug::" "gate: unreadable visibility emits a fallback debug note"
assert_not_contains "$GATE_LOG" "::warning::" "gate: unreadable visibility with probe success emits no warning"

# Case 7: visibility read fails (empty) and the probe fails -> skip with warning + debug note.
run_gate "" 1
assert_contains "$GATE_OUT" "available=false" "gate: unreadable visibility with probe failure is unavailable"
assert_contains "$GATE_LOG" "::warning::" "gate: unreadable visibility with probe failure warns"
assert_contains "$GATE_LOG" "::debug::" "gate: unreadable visibility with probe failure emits a fallback debug note"

rm -rf "$GATE_DIR"


echo ""
echo "=== Rule summary drift guard ==="

GUARD_DIR="$DIR"
# shellcheck source=action/tests/issuekind-drift-guard.sh
. "$DIR/issuekind-drift-guard.sh"

# VS Code DIAGNOSTIC_CATEGORIES is the LSP diagnostic-code catalog the extension
# uses to filter, count, and render editor findings. It is provider-agnostic
# (not GitHub- or GitLab-specific), so it is checked once here. A new LSP-visible
# dead-code kind missing from it leaves the kind uncounted and unfilterable in
# the editor sidebar even though the server emits a squiggle for it.
assert_issuekind_vscode_category_coverage "vscode DIAGNOSTIC_CATEGORIES" \
  "$DIR/../../editors/vscode/src/generated/rules.ts"

# --- VS Code drift guard pipefail regression ---

assert_large_vscode_drift_guard() {
  local work rows output catalog wiring
  work="$(mktemp -d)"
  rows="$(fallow_dead_code_source_rows)"
  catalog="$work/catalog.ts"
  wiring="$work/editors/vscode/test/deadCodeKindDrift.test.ts"
  mkdir -p "$work/action/tests" "$(dirname "$wiring")"
  cp "$DIR/../../editors/vscode/src/generated/rules.ts" "$catalog"
  cp "$DIR/../../editors/vscode/test/deadCodeKindDrift.test.ts" "$wiring"
  # Matching tokens occur before padding that exceeds platform pipe buffers.
  awk 'BEGIN { for (i = 0; i < 20000; i++) print "// large-source padding preserves the existing diagnostic catalog and finding wiring" }' > "$work/padding"
  cat "$work/padding" >> "$catalog"
  cat "$work/padding" >> "$wiring"

  output="$(GUARD_DIR="$work/action/tests" FALLOW_DEAD_CODE_SCHEMA_ROWS_CACHE="$rows" \
    assert_issuekind_vscode_category_coverage "large vscode sources" "$catalog")"
  assert_contains "$output" "✓ large vscode sources: every dead-code Rule appears in DIAGNOSTIC_CATEGORIES" \
    "vscode drift guard: large catalog and wiring pass under pipefail"
  assert_not_contains "$output" "✗" "vscode drift guard: large valid sources have no false omissions"

  awk 'index($0, "\"absent-component-prop\"") == 0' "$catalog" > "$work/missing-code.ts"
  output="$(GUARD_DIR="$work/action/tests" FALLOW_DEAD_CODE_SCHEMA_ROWS_CACHE="$rows" \
    assert_issuekind_vscode_category_coverage "large missing code" "$work/missing-code.ts")"
  assert_contains "$output" 'absent diagnostic code(s): absent-component-prop -> code "absent-component-prop"' \
    "vscode drift guard: large source still rejects a missing diagnostic code"

  awk 'index($0, "field: \"absent_component_props\"") == 0' "$wiring" > "$work/missing-wiring.ts"
  mv "$work/missing-wiring.ts" "$wiring"
  output="$(GUARD_DIR="$work/action/tests" FALLOW_DEAD_CODE_SCHEMA_ROWS_CACHE="$rows" \
    assert_issuekind_vscode_category_coverage "large missing wiring" "$catalog")"
  assert_contains "$output" 'absent result key(s): absent-component-prop -> absent_component_props' \
    "vscode drift guard: large source still rejects a missing counted result key"
  rm -rf "$work"
}

assert_large_vscode_drift_guard

# --- Branded token outcome (issue #2756) ---
#
# The smoke test in test-action.yml reads the broker outcome to decide which
# comment author to expect. The outcome reaches later steps through
# $GITHUB_ENV, because a composite action exposes only its declared outputs.

echo ""
echo "=== Branded token outcome ==="

BROKER_WORK=$(mktemp -d)
mkdir -p "$BROKER_WORK/bin"
cat > "$BROKER_WORK/bin/curl" <<'CURL'
#!/usr/bin/env bash
OIDC_OK='{"value":"oidc-token"}'
[ -z "${BROKER_ARGV_CAPTURE:-}" ] || printf '%s\n' "$*" >> "$BROKER_ARGV_CAPTURE"
case "$*" in
  *"--data @-"*)
    if [ -n "${BROKER_REQ_CAPTURE:-}" ]; then
      cat > "$BROKER_REQ_CAPTURE"
    else
      cat > /dev/null
    fi
    ;;
esac
case "$*" in
  *"/v1/ci/github-token"*)
    [ "${FAKE_BROKER:-ok}" = "ok" ] || exit 28
    if [ -n "${FAKE_BROKER_RESPONSE:-}" ]; then
      printf '%s' "$FAKE_BROKER_RESPONSE"
    else
      printf '%s' '{"data":{"token":"branded-token"}}'
    fi ;;
  *)
    while [ $# -gt 0 ]; do
      if [ "$1" = -K ] && [ -n "${BROKER_ARGV_CAPTURE:-}" ]; then
        cp "$2" "$BROKER_ARGV_CAPTURE.config"
        ls -l "$2" > "$BROKER_ARGV_CAPTURE.mode"
      fi
      shift
    done
    printf '%s' "${FAKE_OIDC_RESPONSE:-$OIDC_OK}" ;;
esac
CURL
chmod +x "$BROKER_WORK/bin/curl"

run_broker() {
  BROKER_OUTPUT="$BROKER_WORK/output"
  BROKER_ENV="$BROKER_WORK/env"
  BROKER_STDOUT_FILE="$BROKER_WORK/stdout"
  BROKER_REQ_FILE="$BROKER_WORK/request.json"
  : > "$BROKER_OUTPUT"
  : > "$BROKER_ENV"
  : > "$BROKER_STDOUT_FILE"
  rm -f "$BROKER_REQ_FILE"
  BROKER_STDERR=$(
    PATH="$BROKER_WORK/bin:$PATH" \
      GITHUB_OUTPUT="$BROKER_OUTPUT" \
      GITHUB_ENV="$BROKER_ENV" \
      BROKER_REQ_CAPTURE="$BROKER_REQ_FILE" \
      ACTIONS_ID_TOKEN_REQUEST_URL="https://token.example/?x=1" \
      ACTIONS_ID_TOKEN_REQUEST_TOKEN="request-token" \
      env "$@" bash "$SCRIPTS_DIR/broker-token.sh" 2>&1 > "$BROKER_STDOUT_FILE"
  )
  BROKER_EXIT=$?
  BROKER_STDOUT=$(cat "$BROKER_STDOUT_FILE")
}

# Backward compatibility: older brokers omit data.permissions and grant both
# pull_requests and checks.
run_broker FAKE_BROKER="ok"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded=true" "broker: a minted token sets the step output"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=true" "broker: omitted permissions grants branded_pr"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=true" "broker: omitted permissions grants branded_checks"
assert_contains "$(cat "$BROKER_OUTPUT")" "token=branded-token" "broker: a minted token emits token output"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_BRANDED=true" \
  "broker: a minted token reaches later steps"
# The reason line is always written, so a branded run clears the cause that an
# earlier run of the action in the same job left behind.
if grep -qx "FALLOW_TOKEN_FALLBACK_REASON=" "$BROKER_ENV"; then
  pass "broker: a minted token clears the fallback cause"
else
  fail "broker: a minted token clears the fallback cause" "no empty FALLOW_TOKEN_FALLBACK_REASON line"
fi
assert_json_value "$(cat "$BROKER_REQ_FILE")" '.stickyComment' "false" \
  "broker: unset BROKER_STICKY_COMMENT sends stickyComment false"

# Request body sends stickyComment matching BROKER_STICKY_COMMENT.
run_broker BROKER_STICKY_COMMENT="true" \
  FAKE_BROKER_RESPONSE='{"data":{"token":"branded-token","permissions":{"pull_requests":"write","checks":"write"}}}'
assert_json_value "$(cat "$BROKER_REQ_FILE")" '.token' "oidc-token" \
  "broker: request body carries the OIDC token"
assert_json_value "$(cat "$BROKER_REQ_FILE")" '.stickyComment' "true" \
  "broker: BROKER_STICKY_COMMENT=true sends stickyComment true"
assert_json_value "$(cat "$BROKER_REQ_FILE")" '.stickyComment | type' "boolean" \
  "broker: stickyComment is a JSON boolean"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded=true" "broker: full permissions sets branded=true"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=true" "broker: full permissions sets branded_pr=true"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=true" "broker: full permissions sets branded_checks=true"

run_broker BROKER_STICKY_COMMENT="false" \
  FAKE_BROKER_RESPONSE='{"data":{"token":"branded-token","permissions":{"checks":"write"}}}'
assert_json_value "$(cat "$BROKER_REQ_FILE")" '.stickyComment' "false" \
  "broker: BROKER_STICKY_COMMENT=false sends stickyComment false"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded=true" "broker: checks-only sets branded=true"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=false" "broker: checks-only sets branded_pr=false"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=true" "broker: checks-only sets branded_checks=true"
assert_contains "$(cat "$BROKER_OUTPUT")" "token=branded-token" "broker: checks-only still emits token output"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_BRANDED=true" "broker: checks-only records branded=true"

# Hosted guardrail checks omit checks: write from data.permissions.
run_broker BROKER_STICKY_COMMENT="true" \
  FAKE_BROKER_RESPONSE='{"data":{"token":"branded-token","permissions":{"pull_requests":"write"}}}'
assert_contains "$(cat "$BROKER_OUTPUT")" "branded=true" "broker: pr-only sets branded=true"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=true" "broker: pr-only sets branded_pr=true"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=false" "broker: pr-only sets branded_checks=false"
assert_contains "$(cat "$BROKER_OUTPUT")" "token=branded-token" "broker: pr-only emits token output"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_BRANDED=true" "broker: pr-only records branded=true"

# Non-write checks permission does not enable branded_checks.
run_broker BROKER_STICKY_COMMENT="true" \
  FAKE_BROKER_RESPONSE='{"data":{"token":"branded-token","permissions":{"pull_requests":"write","checks":"read"}}}'
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=true" "broker: checks read keeps branded_pr=true"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=false" "broker: checks read sets branded_checks=false"

# Explicit null permissions preserves backward compatibility.
run_broker FAKE_BROKER_RESPONSE='{"data":{"token":"branded-token","permissions":null}}'
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=true" "broker: null permissions grants branded_pr"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=true" "broker: null permissions grants branded_checks"

# Read-only permissions (for example metadata: read) fall back cleanly without
# failing the workflow or exposing the token output.
run_broker BROKER_STICKY_COMMENT="false" \
  FAKE_BROKER_RESPONSE='{"data":{"token":"branded-token","permissions":{"metadata":"read"}}}'
if [ "$BROKER_EXIT" -eq 0 ]; then
  pass "broker: metadata-only permissions exits 0"
else
  fail "broker: metadata-only permissions exits 0" "exit ${BROKER_EXIT}"
fi
assert_contains "$BROKER_STDOUT" "::add-mask::branded-token" \
  "broker: metadata-only response still masks the minted token"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded=false" "broker: metadata-only sets branded=false"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=false" "broker: metadata-only sets branded_pr=false"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=false" "broker: metadata-only sets branded_checks=false"
assert_not_contains "$(cat "$BROKER_OUTPUT")" "token=" "broker: metadata-only omits token output"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_BRANDED=false" \
  "broker: metadata-only records branded=false"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_FALLBACK_REASON=broker granted no write permissions" \
  "broker: metadata-only records the fallback cause"

# Malformed non-object permissions (including JSON false) fail closed.
for bad_perms in 'false' '[]' '"write"'; do
  run_broker FAKE_BROKER_RESPONSE="{\"data\":{\"token\":\"branded-token\",\"permissions\":${bad_perms}}}"
  if [ "$BROKER_EXIT" -eq 0 ]; then
    pass "broker: malformed permissions (${bad_perms}) exits 0"
  else
    fail "broker: malformed permissions (${bad_perms}) exits 0" "exit ${BROKER_EXIT}"
  fi
  assert_contains "$(cat "$BROKER_OUTPUT")" "branded=false" "broker: malformed permissions (${bad_perms}) sets branded=false"
  assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=false" "broker: malformed permissions (${bad_perms}) sets branded_pr=false"
  assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=false" "broker: malformed permissions (${bad_perms}) sets branded_checks=false"
  assert_not_contains "$(cat "$BROKER_OUTPUT")" "token=" "broker: malformed permissions (${bad_perms}) omits token output"
  assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_FALLBACK_REASON=broker granted no write permissions" \
    "broker: malformed permissions (${bad_perms}) records no-write-permissions fallback cause"
done

# Concatenated JSON documents or control characters in the token fail closed
# without injecting extra GITHUB_OUTPUT lines.
for bad_resp in \
  '{"data":{"token":"a"}}{"data":{"token":"branded_pr=evil"}}' \
  '{"data":{"token":"a\nbranded_pr=evil"}}'; do
  run_broker FAKE_BROKER_RESPONSE="$bad_resp"
  if [ "$BROKER_EXIT" -eq 0 ]; then
    pass "broker: malformed token payload exits 0"
  else
    fail "broker: malformed token payload exits 0" "exit ${BROKER_EXIT}"
  fi
  assert_contains "$(cat "$BROKER_OUTPUT")" "branded=false" "broker: malformed token payload sets branded=false"
  assert_not_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=evil" "broker: malformed token payload injects no output line"
  assert_not_contains "$(cat "$BROKER_OUTPUT")" "token=" "broker: malformed token payload omits token output"
done

# When stickyComment was requested but the broker granted only checks: write,
# PR comments fall back to GITHUB_TOKEN so FALLOW_TOKEN_BRANDED is false.
run_broker BROKER_STICKY_COMMENT="true" \
  FAKE_BROKER_RESPONSE='{"data":{"token":"branded-token","permissions":{"checks":"write"}}}'
assert_contains "$(cat "$BROKER_OUTPUT")" "branded=true" "broker: sticky requested with checks-only keeps branded=true"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=false" "broker: sticky requested with checks-only sets branded_pr=false"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=true" "broker: sticky requested with checks-only sets branded_checks=true"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_BRANDED=false" \
  "broker: sticky requested with checks-only records FALLOW_TOKEN_BRANDED=false for PR comment author checks"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_FALLBACK_REASON=broker did not grant pull_requests write" \
  "broker: sticky requested with checks-only records the PR fallback cause"

run_broker FAKE_BROKER="timeout"
if [ "$BROKER_EXIT" -eq 0 ]; then
  pass "broker: a broker timeout does not fail the step"
else
  fail "broker: a broker timeout does not fail the step" "exit ${BROKER_EXIT}"
fi
assert_contains "$(cat "$BROKER_OUTPUT")" "branded=false" "broker: a timeout sets the step output"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=false" "broker: a timeout sets branded_pr=false"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=false" "broker: a timeout sets branded_checks=false"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_BRANDED=false" \
  "broker: a timeout reaches later steps"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_FALLBACK_REASON=broker unavailable or declined" \
  "broker: a timeout records the fallback cause"

# The request token stays out of the process arguments. curl gets it in a
# private config file, which the step removes.
BROKER_TMP="$BROKER_WORK/tmp"
mkdir -p "$BROKER_TMP"
cat > "$BROKER_WORK/bin/jq" <<JQ
#!/usr/bin/env bash
[ -z "\${BROKER_ARGV_CAPTURE:-}" ] || printf '%s\n' "\$*" >> "\$BROKER_ARGV_CAPTURE"
exec "$(command -v jq)" "\$@"
JQ
chmod +x "$BROKER_WORK/bin/jq"
run_broker RUNNER_TEMP="$BROKER_TMP" BROKER_ARGV_CAPTURE="$BROKER_WORK/argv"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded=true" "broker: the curl config file still mints a token"
assert_not_contains "$(cat "$BROKER_WORK/argv")" "request-token" "broker: curl and jq have no request token in their arguments"
assert_not_contains "$(cat "$BROKER_WORK/argv")" "oidc-token" "broker: curl and jq have no OIDC token in their arguments"
assert_contains "$(cat "$BROKER_WORK/argv.config")" 'header = "Authorization: Bearer request-token"' \
  "broker: the curl config file has the request token"
assert_contains "$(cat "$BROKER_WORK/argv.mode")" "-rw-------" "broker: only the owner can read the curl config file"
assert_contains "$(cat "$BROKER_WORK/argv")" "-K $BROKER_TMP/fallow-oidc." "broker: the curl config file is in the temporary folder of the job"
if [ -z "$(ls -A "$BROKER_TMP")" ]; then
  pass "broker: the step removes the curl config file"
else
  fail "broker: the step removes the curl config file" "$(ls -A "$BROKER_TMP")"
fi

while IFS='|' read -r setting reason; do
  rm -f "$BROKER_WORK/argv"
  run_broker RUNNER_TEMP="$BROKER_TMP" BROKER_ARGV_CAPTURE="$BROKER_WORK/argv" "$(printf '%b' "$setting")"
  assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_FALLBACK_REASON=$reason" "broker: $setting falls back"
  if [ "$BROKER_EXIT" = 0 ] && [ ! -e "$BROKER_WORK/argv" ]; then
    pass "broker: $setting sends no request"
  else
    fail "broker: $setting sends no request" "exit $BROKER_EXIT"
  fi
done <<'BROKER_BAD'
BRANDED_TOKEN=yes|invalid branded-token setting
BROKER_URL=http://api.fallow.cloud|invalid broker URL
BROKER_URL=file:///etc/passwd|invalid broker URL
BROKER_URL=https://a.example/ x|invalid broker URL
ACTIONS_ID_TOKEN_REQUEST_URL=http://token.example/?x=1|invalid OIDC request URL
ACTIONS_ID_TOKEN_REQUEST_TOKEN=a\nurl=b|invalid OIDC request token
ACTIONS_ID_TOKEN_REQUEST_TOKEN=a"b|invalid OIDC request token
BROKER_BAD

run_broker FAKE_OIDC_RESPONSE='{"value":"a\n::warning::injected"}'
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_FALLBACK_REASON=malformed OIDC token" \
  "broker: an OIDC token with a line break falls back"
assert_not_contains "$BROKER_STDOUT" "::warning::injected" "broker: an OIDC token cannot start a workflow command"

run_broker BRANDED_TOKEN="false"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_FALLBACK_REASON=branded token disabled" \
  "broker: an opt-out records the fallback cause"

# Without an explicit `branded-token: true`, a workflow without id-token
# permission gets the default token silently. An explicit `true` gets one short
# notice. Neither case asks the workflow for more permissions.
run_broker -u ACTIONS_ID_TOKEN_REQUEST_URL BRANDED_TOKEN="auto"
if [ -z "$BROKER_STDERR" ]; then
  pass "broker: the default falls back silently without id-token"
else
  fail "broker: the default falls back silently without id-token" "stderr: ${BROKER_STDERR}"
fi
assert_contains "$(cat "$BROKER_OUTPUT")" "branded=false" \
  "broker: the silent fallback still sets the step output"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_pr=false" \
  "broker: the silent fallback sets branded_pr=false"
assert_contains "$(cat "$BROKER_OUTPUT")" "branded_checks=false" \
  "broker: the silent fallback sets branded_checks=false"
assert_contains "$(cat "$BROKER_ENV")" "FALLOW_TOKEN_FALLBACK_REASON=no id-token permission" \
  "broker: the silent fallback still records the fallback cause"

run_broker -u ACTIONS_ID_TOKEN_REQUEST_URL
if [ -z "$BROKER_STDERR" ]; then
  pass "broker: an unset input falls back silently without id-token"
else
  fail "broker: an unset input falls back silently without id-token" "stderr: ${BROKER_STDERR}"
fi

run_broker -u ACTIONS_ID_TOKEN_REQUEST_URL BRANDED_TOKEN="true"
assert_contains "$BROKER_STDERR" "no id-token permission" \
  "broker: an explicit true names the missing id-token"
assert_not_contains "$BROKER_STDERR" "permissions:" \
  "broker: an explicit true does not suggest more permissions"

# The broker step mints a token only for a run that can post a comment, check
# run, or review. Other runs never request an OIDC token.
BROKER_STEP_IF=$(sed -n '/name: Fallow branded token/,/shell: bash/p' "$DIR/../../action.yml")
BROKER_STEP_BLOCK=$(sed -n '/name: Fallow branded token/,/run: bash/p' "$DIR/../../action.yml")
assert_contains "$BROKER_STEP_IF" "inputs.comment == 'true'" \
  "action.yml: the broker step runs for PR comments"
assert_contains "$BROKER_STEP_IF" "inputs.check-run == 'true'" \
  "action.yml: the broker step runs for check runs"
assert_contains "$BROKER_STEP_IF" "inputs.review-comments == 'true'" \
  "action.yml: the broker step runs for review comments"
assert_contains "$BROKER_STEP_IF" "github.event_name == 'pull_request'" \
  "action.yml: the broker step runs only on pull_request events"
assert_contains "$BROKER_STEP_IF" "inputs.check-run == 'true' && inputs.command != 'fix' && inputs.command != 'security'" \
  "action.yml: the broker step skips check-run for fix and security"
assert_contains "$BROKER_STEP_IF" "inputs.review-comments == 'true' && inputs.command != 'fix' && inputs.command != 'security'" \
  "action.yml: the broker step skips review-comments for fix and security"
assert_contains "$BROKER_STEP_BLOCK" "BROKER_STICKY_COMMENT: \${{ inputs.comment == 'true' || (inputs.review-comments == 'true' && inputs.command != 'fix' && inputs.command != 'security') }}" \
  "action.yml: the broker step passes BROKER_STICKY_COMMENT matching PR comment or review posting"
assert_contains "$(grep -A3 '^  branded-token:' "$DIR/../../action.yml")" "default: 'auto'" \
  "action.yml: branded-token defaults to auto"

# Each posting step selects the branded token only when the broker granted the
# matching write permission, falling back to inputs.github-token otherwise.
COMMENT_STEP_BLOCK=$(sed -n '/name: Post PR comment/,/run: bash/p' "$DIR/../../action.yml")
assert_not_contains "$COMMENT_STEP_BLOCK" "inputs.command != 'security'" \
  "action.yml: Post PR comment allows security when comment is enabled"
CHECK_RUN_STEP_BLOCK=$(sed -n '/name: Post check run/,/run: bash/p' "$DIR/../../action.yml")
REVIEW_STEP_BLOCK=$(sed -n '/name: Post review comments/,/run: bash/p' "$DIR/../../action.yml")
assert_contains "$COMMENT_STEP_BLOCK" \
  "GH_TOKEN: \${{ steps.fallow-token.outputs.branded_pr == 'true' && steps.fallow-token.outputs.token || inputs.github-token }}" \
  "action.yml: Post PR comment gates branded token on branded_pr"
assert_contains "$CHECK_RUN_STEP_BLOCK" \
  "GH_TOKEN: \${{ steps.fallow-token.outputs.branded_checks == 'true' && steps.fallow-token.outputs.token || inputs.github-token }}" \
  "action.yml: Post check run gates branded token on branded_checks"
assert_contains "$REVIEW_STEP_BLOCK" \
  "GH_TOKEN: \${{ steps.fallow-token.outputs.branded_pr == 'true' && steps.fallow-token.outputs.token || inputs.github-token }}" \
  "action.yml: Post review comments gates branded token on branded_pr"

# artifacts-dir description must not promise removed fallow-analysis-args.sh and
# must document step outputs and unique directories on repeated invocations.
ARTIFACTS_DIR_DESC=$(sed -n '/^  artifacts-dir:/,/^  [a-z]/p' "$DIR/../../action.yml")
assert_not_contains "$ARTIFACTS_DIR_DESC" "fallow-analysis-args.sh" \
  "action.yml: artifacts-dir does not promise removed fallow-analysis-args.sh"
assert_contains "$ARTIFACTS_DIR_DESC" "current step outputs" \
  "action.yml: artifacts-dir documents that current step outputs identify fresh reports"
assert_contains "$ARTIFACTS_DIR_DESC" "unique directory per invocation" \
  "action.yml: artifacts-dir advises a unique directory per invocation"

# Scoped summaries must not claim health metrics cover the whole project.
SCOPE_FOOTNOTE_WORK=$(mktemp -d)
mkdir -p "$SCOPE_FOOTNOTE_WORK/bin"
cat > "$SCOPE_FOOTNOTE_WORK/bin/fallow" <<'SH'
#!/usr/bin/env bash
case "$*" in
  *"--format json"*) printf '{"kind":"health"}\n' ;;
  *"--format github-summary"*) printf '## Fallow report\n' ;;
esac
SH
chmod +x "$SCOPE_FOOTNOTE_WORK/bin/fallow"
printf '{"kind":"health"}\n' > "$SCOPE_FOOTNOTE_WORK/fallow-results.json"
printf '["src/a.ts"]\n' > "$SCOPE_FOOTNOTE_WORK/fallow-changed-files.json"
for cmd in "" "health" "dead-code"; do
  summary_out="$SCOPE_FOOTNOTE_WORK/summary-${cmd:-combined}.md"
  (
    cd "$SCOPE_FOOTNOTE_WORK" || exit 1
    FALLOW_BIN="$SCOPE_FOOTNOTE_WORK/bin/fallow" \
      FALLOW_COMMAND="$cmd" \
      CHANGED_SINCE="abcdef1234567890" \
      GITHUB_REPOSITORY="owner/repo" \
      GITHUB_SERVER_URL="https://github.com" \
      GITHUB_STEP_SUMMARY="$summary_out" \
      FALLOW_RESULTS_FILE="$SCOPE_FOOTNOTE_WORK/fallow-results.json" \
      FALLOW_SCOPED_RESULTS_FILE="$SCOPE_FOOTNOTE_WORK/fallow-results-scoped.json" \
      FALLOW_CHANGED_FILES_FILE="$SCOPE_FOOTNOTE_WORK/fallow-changed-files.json" \
      bash "$SCRIPTS_DIR/summary.sh" >/dev/null 2>&1
  )
  FOOTNOTE_TEXT=$(cat "$summary_out")
  assert_not_contains "$FOOTNOTE_TEXT" "Health metrics cover the whole project" \
    "summary.sh (${cmd:-combined}): scoped footnote does not claim whole-project health metrics"
  assert_contains "$FOOTNOTE_TEXT" "Scoped to files changed since [\`abcdef1\`](https://github.com/owner/repo/commit/abcdef1234567890)." \
    "summary.sh (${cmd:-combined}): scoped footnote names the changed-since ref"
done
# Refs containing backticks or parentheses must keep valid Markdown and URLs.
summary_special="$SCOPE_FOOTNOTE_WORK/summary-special.md"
(
  cd "$SCOPE_FOOTNOTE_WORK" || exit 1
  FALLOW_BIN="$SCOPE_FOOTNOTE_WORK/bin/fallow" \
    FALLOW_COMMAND="health" \
    CHANGED_SINCE='v1`a)b' \
    GITHUB_REPOSITORY="owner/repo" \
    GITHUB_SERVER_URL="https://github.com" \
    GITHUB_STEP_SUMMARY="$summary_special" \
    FALLOW_RESULTS_FILE="$SCOPE_FOOTNOTE_WORK/fallow-results.json" \
    FALLOW_SCOPED_RESULTS_FILE="$SCOPE_FOOTNOTE_WORK/fallow-results-scoped.json" \
    FALLOW_CHANGED_FILES_FILE="$SCOPE_FOOTNOTE_WORK/fallow-changed-files.json" \
    bash "$SCRIPTS_DIR/summary.sh" >/dev/null 2>&1
)
SPECIAL_FOOTNOTE=$(cat "$summary_special")
assert_contains "$SPECIAL_FOOTNOTE" 'Scoped to files changed since [``v1`a)b``](https://github.com/owner/repo/commit/v1%60a%29b).' \
  "summary.sh: escapes backticks and encodes parentheses in scoped footnote ref"
rm -rf "$SCOPE_FOOTNOTE_WORK"

rm -rf "$BROKER_WORK"

# --- Untrusted event code-config enforcement ---
echo ""
echo "=== Untrusted event code-config enforcement ==="
CC_WORK=$(mktemp -d)
mkdir -p "$CC_WORK/bin" "$CC_WORK/repo"
cat > "$CC_WORK/bin/fallow" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" > "$CC_ARGS_LOG"
printf '%s\n' "${FALLOW_CODE_CONFIG:-}" > "$CC_ENV_LOG"
printf '{"protocol_version":1,"exit_code":0,"summary":{"total_findings":0},"findings":[]}\n'
SH
chmod +x "$CC_WORK/bin/fallow"

# pull_request_target forces FALLOW_CODE_CONFIG=deny without appending an
# unknown flag for pinned 4.0.x CLIs
(
  cd "$CC_WORK/repo" || exit 1
  PATH="$CC_WORK/bin:$PATH" \
    CC_ARGS_LOG="$CC_WORK/args.log" \
    CC_ENV_LOG="$CC_WORK/env.log" \
    GITHUB_OUTPUT="$CC_WORK/github_output" \
    EVENT_NAME="pull_request_target" \
    FALLOW_CODE_CONFIG="allow" \
    INPUT_ROOT="." \
    INPUT_COMMAND="dead-code" \
    FALLOW_SCOPE_CHANGED_SINCE="" \
    bash "$SCRIPTS_DIR/analyze.sh" >/dev/null 2>&1
)
CC_RC=$?
[ "$CC_RC" -eq 0 ] && pass "analyze.sh: pull_request_target completes when static config succeeds" \
  || fail "analyze.sh: pull_request_target completes when static config succeeds" "got $CC_RC"
assert_not_contains "$(cat "$CC_WORK/args.log")" "--code-config" \
  "analyze.sh: pull_request_target stays compatible with 4.0.x CLIs (env-only deny)"
if [ "$(cat "$CC_WORK/env.log")" = deny ]; then
  pass "analyze.sh: pull_request_target overrides FALLOW_CODE_CONFIG=allow to deny"
else
  fail "analyze.sh: pull_request_target must set FALLOW_CODE_CONFIG to deny" "$(cat "$CC_WORK/env.log")"
fi

for args in "--code-config allow" $'--no-cache\n--code-config allow'; do
  (
    cd "$CC_WORK/repo" || exit 1
    PATH="$CC_WORK/bin:$PATH" \
      CC_ARGS_LOG="$CC_WORK/args2.log" \
      CC_ENV_LOG="$CC_WORK/env2.log" \
      GITHUB_OUTPUT="$CC_WORK/github_output2" \
      EVENT_NAME="pull_request_target" \
      INPUT_ROOT="." \
      INPUT_COMMAND="dead-code" \
      INPUT_ARGS="$args" \
      FALLOW_SCOPE_CHANGED_SINCE="" \
      bash "$SCRIPTS_DIR/analyze.sh" >/dev/null 2>&1
  )
  CC_ALLOW_RC=$?
  [ "$CC_ALLOW_RC" -eq 2 ] && pass "analyze.sh: pull_request_target refuses --code-config allow with exit 2" \
    || fail "analyze.sh: pull_request_target refuses --code-config allow with exit 2" "got $CC_ALLOW_RC"
done
rm -rf "$CC_WORK"

# --- Change scope step ---

# shellcheck source=scope.sh
source "$DIR/scope.sh"

# --- Mutation testing ---

# shellcheck source=mutation.sh
source "$DIR/mutation.sh"

# --- Gate exit-code matrix ---

# shellcheck source=exit-code-matrix.sh
source "$DIR/exit-code-matrix.sh"

# --- Scoped config-change approvals ---

if bash "$DIR/approvals.sh"; then
  PASSED=$((PASSED + 1))
else
  FAILED=$((FAILED + 1))
  ERRORS+=("approvals.sh failed")
fi

rm -rf "$RUN_SH_RUNNER_TEMP"

# --- Summary ---

echo ""
echo "================================"
echo "  $PASSED passed, $FAILED failed"
echo "================================"

if [ "$FAILED" -gt 0 ]; then
  echo ""
  echo "Failures:"
  for err in "${ERRORS[@]}"; do
    echo "  ✗ $err"
  done
  exit 1
fi
