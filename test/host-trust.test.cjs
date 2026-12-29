const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { PassThrough } = require("node:stream");
const test = require("node:test");
const {
  normalizeFingerprint,
  parseKeyscanOutput,
  probeHostKeys,
  readKnownHostsFingerprints,
  verifyTrustedHost
} = require("../src/host-trust.cjs");

function keyBlob(type, seed = "orbitdesk-test-key") {
  const algorithm = Buffer.from(type, "ascii");
  const length = Buffer.alloc(4);
  length.writeUInt32BE(algorithm.length, 0);
  const payload = crypto.createHash("sha256").update(seed).digest();
  return Buffer.concat([length, algorithm, payload]);
}

function keyLine(host, type, seed = "orbitdesk-test-key") {
  return `${host} ${type} ${keyBlob(type, seed).toString("base64")}`;
}

function fingerprint(type, seed = "orbitdesk-test-key") {
  return `SHA256:${crypto
    .createHash("sha256")
    .update(keyBlob(type, seed))
    .digest("base64")
    .replace(/=+$/g, "")}`;
}

test("host fingerprints and ssh-keyscan output are normalized and validated", () => {
  const fp = fingerprint("ssh-ed25519");
  assert.equal(normalizeFingerprint(` ${fp}= `), fp);
  assert.equal(normalizeFingerprint(fp.replace("SHA256:", "sha256:")), fp);
  assert.throws(() => normalizeFingerprint("MD5:aa:bb"), /SHA256/);
  assert.throws(() => normalizeFingerprint("SHA256:short"), /SHA256/);

  const text = [
    `# comment`,
    keyLine("[192.0.2.10]:2222", "ssh-ed25519"),
    keyLine("[192.0.2.10]:2222", "ssh-rsa"),
    keyLine("192.0.2.10", "ssh-ed25519", "wrong-port"),
    `[192.0.2.10]:2222 ssh-ed25519 not-base64!`,
    `[192.0.2.10]:2222 ssh-ed25519 ${keyBlob("ssh-rsa").toString("base64")}`,
    `malicious value here`
  ].join("\n");
  const parsed = parseKeyscanOutput(text, {
    host: "192.0.2.10",
    port: 2222
  });
  assert.equal(parsed.ok, true);
  assert.equal(parsed.host, "192.0.2.10");
  assert.equal(parsed.port, 2222);
  assert.equal(parsed.algorithm, "ssh-ed25519");
  assert.equal(parsed.fingerprint, fp);
  assert.equal(parsed.keys.length, 2);
  assert.equal(parsed.keys[0].type, "ssh-ed25519");
  assert.equal(parsed.keys[1].type, "ssh-rsa");
  assert.equal(parsed.keys[1].fingerprint, fingerprint("ssh-rsa"));

  assert.throws(
    () => parseKeyscanOutput("not a key line\ninvalid", { host: "192.0.2.10", port: 22 }),
    { code: "HOST_KEY_PARSE_FAILED" }
  );
});

test("known_hosts fingerprints are parsed for standard and custom ports", (context) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-known-"));
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const file = path.join(directory, "known_hosts");
  fs.writeFileSync(file, [
    `# header`,
    `|1|hashed-entry ssh-ed25519 ${keyBlob("ssh-ed25519").toString("base64")}`,
    keyLine("192.0.2.10", "ssh-ed25519", "standard"),
    keyLine("[192.0.2.10]:2222", "ecdsa-sha2-nistp256", "custom"),
    keyLine("[2001:db8::1]:2200", "ssh-ed25519", "ipv6")
  ].join("\n"));

  const standard = readKnownHostsFingerprints(file, "192.0.2.10", 22);
  assert.equal(standard.fingerprint, fingerprint("ssh-ed25519", "standard"));
  const custom = readKnownHostsFingerprints(file, "192.0.2.10", 2222);
  assert.equal(custom.algorithm, "ecdsa-sha2-nistp256");
  assert.equal(custom.fingerprint, fingerprint("ecdsa-sha2-nistp256", "custom"));
  const ipv6 = readKnownHostsFingerprints(file, "2001:db8::1", 2200);
  assert.equal(ipv6.fingerprint, fingerprint("ssh-ed25519", "ipv6"));
  assert.equal(readKnownHostsFingerprints(file, "203.0.113.9", 22), null);
  assert.equal(readKnownHostsFingerprints(file).length, 3);
});

test("verifyTrustedHost handles unknown keys, matches, changes, cache and probe errors", async () => {
  const expected = fingerprint("ssh-ed25519");
  const unknown = await verifyTrustedHost({ ip: "192.0.2.10", port: 22 }, {
    probeImpl() {
      throw new Error("must not probe without expected fingerprint");
    }
  });
  assert.equal(unknown.ok, true);
  assert.equal(unknown.unknown, true);

  const matching = await verifyTrustedHost({
    ip: "192.0.2.10",
    port: 22,
    hostKeyFingerprint: expected
  }, {
    probeImpl() {
      return {
        host: "192.0.2.10",
        port: 22,
        keys: [{ type: "ssh-ed25519", fingerprint: expected }],
        fingerprint: expected,
        algorithm: "ssh-ed25519"
      };
    }
  });
  assert.equal(matching.ok, true);
  assert.equal(matching.fingerprint, expected);
  assert.equal(matching.algorithm, "ssh-ed25519");

  const changed = await verifyTrustedHost({
    ip: "192.0.2.10",
    port: 22,
    hostKeyFingerprint: expected
  }, {
    probeImpl() {
      return {
        host: "192.0.2.10",
        port: 22,
        keys: [{
          type: "ssh-ed25519",
          fingerprint: fingerprint("ssh-ed25519", "rotated")
        }],
        fingerprint: fingerprint("ssh-ed25519", "rotated"),
        algorithm: "ssh-ed25519"
      };
    }
  });
  assert.equal(changed.ok, false);
  assert.equal(changed.code, "HOST_KEY_CHANGED");
  assert.equal(changed.expectedFingerprint, expected);
  assert.notEqual(changed.actualFingerprint, expected);

  let probeCalls = 0;
  const cached = await verifyTrustedHost({
    ip: "192.0.2.10",
    port: 22,
    hostKeyFingerprint: expected,
    hostKeyVerifiedAt: Date.now() - 1000
  }, {
    probeImpl() {
      probeCalls += 1;
      throw new Error("should not be called");
    }
  });
  assert.equal(cached.ok, true);
  assert.equal(cached.cached, true);
  assert.equal(probeCalls, 0);

  const failed = await verifyTrustedHost({
    ip: "192.0.2.10",
    port: 22,
    hostKeyFingerprint: expected
  }, {
    probeImpl() {
      const error = new Error("keyscan unavailable");
      error.code = "HOST_KEY_PROBE_FAILED";
      throw error;
    }
  });
  assert.equal(failed.ok, false);
  assert.equal(failed.code, "HOST_KEY_PROBE_FAILED");
  assert.match(failed.error, /keyscan unavailable/);
});

test("proxyJump verification uses isolated known_hosts without direct keyscan", async (context) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-jump-trust-"));
  const knownHostsFile = path.join(directory, "known_hosts");
  context.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const expected = fingerprint("ssh-ed25519", "jump-target");
  fs.writeFileSync(knownHostsFile, `${keyLine(
    "192.0.2.10",
    "ssh-ed25519",
    "jump-target"
  )}\n`);

  let probeCalls = 0;
  const verified = await verifyTrustedHost({
    ip: "192.0.2.10",
    port: 22,
    proxyJump: "ops@jump.example:2222",
    hostKeyFingerprint: expected,
    hostKeyVerifiedAt: 0
  }, {
    knownHostsFile,
    proxyJump: "ops@jump.example:2222",
    probeImpl() {
      probeCalls += 1;
      throw new Error("direct probe must not run for ProxyJump");
    }
  });
  assert.equal(verified.ok, true);
  assert.equal(verified.fallback, true);
  assert.equal(verified.proxyJump, true);
  assert.equal(verified.fingerprint, expected);
  assert.equal(verified.algorithm, "ssh-ed25519");
  assert.equal(probeCalls, 0);

  const changed = await verifyTrustedHost({
    ip: "192.0.2.10",
    port: 22,
    proxyJump: "ops@jump.example:2222",
    hostKeyFingerprint: fingerprint("ssh-ed25519", "different")
  }, {
    knownHostsFile,
    proxyJump: "ops@jump.example:2222",
    probeImpl() {
      probeCalls += 1;
      throw new Error("direct probe must not run for ProxyJump");
    }
  });
  assert.equal(changed.ok, false);
  assert.equal(changed.code, "HOST_KEY_CHANGED");
  assert.equal(changed.expectedFingerprint, fingerprint("ssh-ed25519", "different"));
  assert.equal(changed.actualFingerprint, expected);
  assert.equal(probeCalls, 0);

  const missing = await verifyTrustedHost({
    ip: "192.0.2.10",
    port: 22,
    proxyJump: "ops@jump.example:2222",
    hostKeyFingerprint: expected
  }, {
    knownHostsFile: path.join(directory, "empty-known-hosts"),
    proxyJump: "ops@jump.example:2222"
  });
  assert.equal(missing.ok, false);
  assert.equal(missing.code, "HOST_KEY_PROBE_FAILED");
  assert.match(missing.error, /跳板机/);
});

test("probeHostKeys runs ssh-keyscan without a shell and enforces timeout/input validation", async () => {
  const output = `${keyLine("[192.0.2.55]:2222", "ssh-ed25519", "probe")}\n`;
  const calls = [];
  let timedOutKill = false;
  const result = await probeHostKeys({ ip: "192.0.2.55", port: 2222 }, {
    timeoutMs: 1000,
    runtime: {
      spawn(command, args, options) {
        calls.push({ command, args, options });
        const child = new EventEmitter();
        child.stdout = new PassThrough();
        child.stderr = new PassThrough();
        child.kill = () => {
          timedOutKill = true;
          return true;
        };
        setImmediate(() => {
          child.stdout.write(output);
          child.stdout.end();
          child.emit("close", 0, null);
        });
        return child;
      }
    }
  });
  assert.equal(result.ok, true);
  assert.equal(result.fingerprint, fingerprint("ssh-ed25519", "probe"));
  assert.equal(calls.length, 1);
  assert.equal(calls[0].command, "/usr/bin/ssh-keyscan");
  assert.deepEqual(calls[0].args, ["-T", "1", "-p", "2222", "192.0.2.55"]);
  assert.equal(calls[0].options.shell, false);
  assert.equal(calls[0].options.stdio[0], "ignore");
  assert.equal(timedOutKill, false);

  await assert.rejects(
    () => probeHostKeys({ ip: "192.0.2.55", port: 22 }, {
      timeoutMs: 40,
      runtime: {
        spawn() {
          const child = new EventEmitter();
          child.stdout = new PassThrough();
          child.stderr = new PassThrough();
          child.kill = () => {
            timedOutKill = true;
            return true;
          };
          return child;
        }
      }
    }),
    { code: "HOST_KEY_PROBE_TIMEOUT" }
  );
  assert.equal(timedOutKill, true);
  await assert.rejects(
    () => probeHostKeys({ ip: "-oProxyCommand=bad", port: 22 }),
    /主机地址格式无效/
  );
});
