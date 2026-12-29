const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  createComponentManager,
  manifestSignaturePayload,
  manifestHash,
  normalizePublicKeyPem,
  stableStringify,
  verifyManifestSignature
} = require("../src/component-manager.cjs");
const {
  buildImportedComponentBundle,
  loadManifestWithSidecarSignature
} = require("../src/component-manifest-bundle.cjs");

test("stable manifest signatures verify against explicitly trusted Ed25519 keys", () => {
  assert.equal(
    stableStringify({ b: 1, a: { d: 2, c: [3, { z: 1, y: 2 }] } }),
    '{"a":{"c":[3,{"y":2,"z":1}],"d":2},"b":1}'
  );
  const keyPair = crypto.generateKeyPairSync("ed25519");
  const publicKeyPem = keyPair.publicKey.export({
    type: "spki",
    format: "pem"
  });
  const keyInfo = normalizePublicKeyPem(publicKeyPem);
  assert.match(keyInfo.keyId, /^ed25519:[0-9a-f]{16}$/);

  const unsigned = {
    source: "offline-test",
    components: {
      browser: {
        version: "1.0.0",
        archive: "browser.zip",
        target: "serve/browser",
        sha256: "a".repeat(64)
      }
    }
  };
  const signature = {
    algorithm: "ed25519",
    keyId: keyInfo.keyId,
    value: crypto.sign(
      null,
      manifestSignaturePayload(unsigned),
      keyPair.privateKey
    ).toString("base64")
  };
  const signed = { ...unsigned, signature };

  assert.equal(verifyManifestSignature(unsigned, []).status, "unsigned");
  const untrusted = verifyManifestSignature(signed, []);
  assert.equal(untrusted.status, "untrusted");
  assert.equal(untrusted.verified, false);
  const trusted = verifyManifestSignature(signed, [{
    keyId: keyInfo.keyId,
    publicKeyPem
  }]);
  assert.equal(trusted.status, "verified");
  assert.equal(trusted.verified, true);

  const tampered = {
    ...signed,
    components: {
      browser: {
        ...unsigned.components.browser,
        sha256: "b".repeat(64)
      }
    }
  };
  assert.equal(
    verifyManifestSignature(tampered, [{ keyId: keyInfo.keyId, publicKeyPem }]).status,
    "invalid"
  );
});

test("component manager persists trusted key metadata and revokes trust safely", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-trust-"));
  try {
    const manager = createComponentManager({ rootDirectory: root });
    const keyPair = crypto.generateKeyPairSync("ed25519");
    const publicKeyPem = keyPair.publicKey.export({
      type: "spki",
      format: "pem"
    });
    const added = manager.addTrustedKey(publicKeyPem, { label: "release-key.pem" });
    assert.equal(added.ok, true);
    assert.equal(added.added, true);
    assert.equal(added.key.algorithm, "ed25519");
    assert.equal(added.key.label, "release-key.pem");
    assert.equal(addCount(manager.listTrustedKeys()), 1);
    assert.equal("publicKeyPem" in manager.listTrustedKeys().keys[0], false);
    assert.equal(fs.statSync(manager.paths.trustedKeysFile).mode & 0o777, 0o600);

    const repeated = manager.addTrustedKey(publicKeyPem, { label: "duplicate" });
    assert.equal(repeated.added, false);
    assert.equal(addCount(manager.listTrustedKeys()), 1);
    const removed = manager.removeTrustedKey(added.key.keyId);
    assert.equal(removed.removed, added.key.keyId);
    assert.equal(addCount(manager.listTrustedKeys()), 0);
    assert.throws(() => manager.removeTrustedKey("ed25519:0000000000000000"), /不存在/);

    const rsa = crypto.generateKeyPairSync("rsa", { modulusLength: 2048 });
    const rsaPem = rsa.publicKey.export({ type: "spki", format: "pem" });
    assert.throws(() => normalizePublicKeyPem(rsaPem), /Ed25519/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

function addCount(list) {
  return Array.isArray(list?.keys) ? list.keys.length : 0;
}

test("multi-source bundles select the newest component and preserve each archive root", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-bundle-"));
  try {
    const firstRoot = path.join(root, "first");
    const secondRoot = path.join(root, "second");
    fs.mkdirSync(firstRoot);
    fs.mkdirSync(secondRoot);
    const firstPath = path.join(firstRoot, "manifest.json");
    const secondPath = path.join(secondRoot, "manifest.json");
    fs.writeFileSync(firstPath, JSON.stringify({
      source: "first",
      components: {
        browser: {
          version: "1.0.0",
          archive: "browser.zip",
          target: "serve/browser",
          sha256: "a".repeat(64)
        }
      }
    }));
    fs.writeFileSync(secondPath, JSON.stringify({
      source: "second",
      components: {
        browser: {
          version: "2.0.0",
          archive: "browser.zip",
          target: "serve/browser",
          sha256: "b".repeat(64)
        }
      }
    }));
    const bundle = buildImportedComponentBundle([firstPath, secondPath], {
      verifyManifestSignature: () => ({
        status: "unsigned",
        verified: false,
        message: "unsigned"
      })
    });
    assert.equal(bundle.sources.length, 2);
    assert.equal(bundle.components[0].version, "2.0.0");
    assert.equal(bundle.components[0].sourceName, "manifest.json");
    assert.equal(bundle.componentRoots.browser, secondRoot);
    assert.equal(bundle.warnings.length, 2);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("multi-source bundles load sidecar signatures and resolve same-version conflicts safely", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-bundle-sig-"));
  try {
    const signedRoot = path.join(root, "signed");
    const unsignedRoot = path.join(root, "unsigned");
    fs.mkdirSync(signedRoot);
    fs.mkdirSync(unsignedRoot);
    const signedPath = path.join(signedRoot, "signed.json");
    const unsignedPath = path.join(unsignedRoot, "unsigned.json");
    const manifest = {
      source: "signed",
      components: {
        browser: {
          version: "3.0.0",
          archive: "browser.zip",
          target: "serve/browser",
          sha256: "c".repeat(64)
        }
      }
    };
    fs.writeFileSync(signedPath, JSON.stringify(manifest));
    fs.writeFileSync(`${signedPath}.sig.json`, JSON.stringify({
      algorithm: "ed25519",
      keyId: "ed25519:0123456789abcdef",
      value: "A".repeat(88)
    }));
    fs.writeFileSync(unsignedPath, JSON.stringify({
      source: "unsigned",
      components: {
        browser: {
          version: "3.0.0",
          archive: "browser.zip",
          target: "serve/browser",
          sha256: "d".repeat(64)
        }
      }
    }));
    const loadedSidecar = loadManifestWithSidecarSignature(signedPath);
    assert.equal(loadedSidecar.signature.keyId, "ed25519:0123456789abcdef");

    const bundle = buildImportedComponentBundle([unsignedPath, signedPath], {
      verifyManifestSignature: (parsed) => parsed.signature
        ? {
            status: "verified",
            verified: true,
            keyId: parsed.signature.keyId,
            message: "verified"
          }
        : {
            status: "unsigned",
            verified: false,
            message: "unsigned"
          }
    });
    assert.equal(bundle.components[0].sha256, "c".repeat(64));
    assert.equal(bundle.components[0].signatureStatus, "verified");
    assert.equal(bundle.componentRoots.browser, signedRoot);

    assert.throws(() => buildImportedComponentBundle([signedPath, unsignedPath], {
      verifyManifestSignature: () => ({
        status: "verified",
        verified: true,
        keyId: "ed25519:0123456789abcdef",
        message: "verified"
      })
    }), /同版本但内容冲突/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("multi-source bundles reject invalid sources while keeping valid ones", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-bundle-reject-"));
  try {
    const goodPath = path.join(root, "good.json");
    const badPath = path.join(root, "bad.json");
    fs.writeFileSync(goodPath, JSON.stringify({
      source: "good",
      components: {
        browser: {
          version: "1.2.3",
          archive: "browser.zip",
          target: "serve/browser",
          sha256: "e".repeat(64)
        }
      }
    }));
    fs.writeFileSync(badPath, JSON.stringify({
      source: "bad",
      components: {
        browser: {
          version: "2.0.0",
          archive: "/absolute.zip",
          target: "serve/browser",
          sha256: "f".repeat(64)
        }
      }
    }));
    const bundle = buildImportedComponentBundle([badPath, goodPath], {
      verifyManifestSignature: () => ({
        status: "unsigned",
        verified: false,
        message: "unsigned"
      })
    });
    assert.equal(bundle.components.length, 1);
    assert.equal(bundle.sources[0].status, "invalid");
    assert.equal(bundle.sources[1].componentCount, 1);
    assert.match(bundle.warnings.join(" "), /bad\.json/);
    assert.throws(() => buildImportedComponentBundle([badPath], {
      verifyManifestSignature: () => ({
        status: "unsigned",
        verified: false,
        message: "unsigned"
      })
    }), /归档路径/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("multi-source signed manifest trust is wired through main, preload and UI", () => {
  const main = fs.readFileSync(
    path.join(__dirname, "..", "src", "main.cjs"),
    "utf8"
  );
  const bundle = fs.readFileSync(
    path.join(__dirname, "..", "src", "component-manifest-bundle.cjs"),
    "utf8"
  );
  const preload = fs.readFileSync(
    path.join(__dirname, "..", "src", "preload.cjs"),
    "utf8"
  );
  const components = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "components.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "components.css"),
    "utf8"
  );
  assert.match(main, /multiSelections/);
  assert.match(main, /buildImportedComponentBundle/);
  assert.match(main, /verifyManifestSignature/);
  assert.match(bundle, /\.sig\.json/);
  assert.match(main, /componentRoots/);
  assert.match(main, /orbit:components-trusted-keys/);
  assert.match(main, /orbit:components-add-trusted-key/);
  assert.match(main, /orbit:components-remove-trusted-key/);
  assert.match(preload, /listTrustedKeys/);
  assert.match(preload, /addTrustedKey/);
  assert.match(preload, /removeTrustedKey/);
  assert.match(components, /renderTrustedKeys/);
  assert.match(components, /signatureStatusLabel/);
  assert.match(components, /component-source-summary/);
  assert.match(components, /data-component-action="add-trusted-key"/);
  assert.match(components, /data-component-action="remove-trusted-key"/);
  assert.match(components, /data-component-trusted-keys/);
  assert.match(css, /\.component-trust-panel\s*\{/);
  assert.match(css, /\.component-trust-row\s*\{/);
  assert.match(css, /\.component-source-summary\s*\{/);
});

function signedManifestFixture(overrides = {}) {
  const keyPair = crypto.generateKeyPairSync("ed25519");
  const publicKeyPem = keyPair.publicKey.export({
    type: "spki",
    format: "pem"
  });
  const keyInfo = normalizePublicKeyPem(publicKeyPem);
  const unsigned = {
    source: `offline-revocation-test-${crypto.randomUUID()}`,
    components: {
      browser: {
        version: "4.0.0",
        archive: "browser.zip",
        target: "serve/browser",
        sha256: "1".repeat(64)
      }
    }
  };
  const signatureMetadata = {};
  if (overrides.expiresAt !== undefined) {
    signatureMetadata.expiresAt = overrides.expiresAt;
  }
  const signature = {
    ...signatureMetadata,
    algorithm: "ed25519",
    keyId: keyInfo.keyId,
    value: crypto.sign(
      null,
      manifestSignaturePayload(unsigned),
      keyPair.privateKey
    ).toString("base64")
  };
  const signed = { ...unsigned, signature };
  return {
    keyPair,
    publicKeyPem,
    keyInfo,
    unsigned,
    signed,
    inputHash: manifestHash(signed),
    trustedKey: { keyId: keyInfo.keyId, publicKeyPem }
  };
}

test("signature expiry accepts ISO and millisecond timestamps and rejects expired signatures", () => {
  const now = Date.UTC(2030, 4, 1, 12, 0, 0);
  const active = signedManifestFixture({
    expiresAt: "2030-05-01T12:00:00Z"
  });
  const activeResult = verifyManifestSignature(
    active.signed,
    [active.trustedKey],
    { nowMs: now - 1 }
  );
  assert.equal(activeResult.status, "verified");
  assert.equal(activeResult.verified, true);
  assert.equal(activeResult.expiresAt, "2030-05-01T12:00:00.000Z");
  assert.equal(activeResult.revoked, false);

  const boundary = verifyManifestSignature(
    active.signed,
    [active.trustedKey],
    { nowMs: now }
  );
  assert.equal(boundary.status, "expired");
  assert.equal(boundary.verified, false);
  assert.match(boundary.reason, /有效期/);

  const millisecondFixture = signedManifestFixture({
    expiresAt: now + 60_000
  });
  const millisecondResult = verifyManifestSignature(
    millisecondFixture.signed,
    [millisecondFixture.trustedKey],
    { nowMs: now }
  );
  assert.equal(millisecondResult.status, "verified");
  assert.equal(
    millisecondResult.expiresAt,
    new Date(now + 60_000).toISOString()
  );

  const malformed = signedManifestFixture({
    expiresAt: "2030-02-29"
  });
  assert.equal(
    verifyManifestSignature(malformed.signed, [malformed.trustedKey]).status,
    "invalid"
  );
  const outOfRange = signedManifestFixture({
    expiresAt: Date.UTC(2200, 0, 1)
  });
  assert.equal(
    verifyManifestSignature(outOfRange.signed, [outOfRange.trustedKey]).status,
    "invalid"
  );
});

test("manager persists key and manifest revocations and recovers after removal", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-revoke-"));
  try {
    const fixture = signedManifestFixture();
    const manager = createComponentManager({ rootDirectory: root });
    manager.addTrustedKey(fixture.publicKeyPem, { label: "release" });
    assert.equal(manager.verifyManifestSignature(fixture.signed).status, "verified");

    const keyRevoked = manager.addRevocation({
      keyId: fixture.keyInfo.keyId,
      reason: "密钥疑似泄露"
    });
    assert.equal(keyRevoked.added, true);
    assert.equal(keyRevoked.revocation.keyId, fixture.keyInfo.keyId);
    assert.equal(fs.statSync(manager.paths.revocationsFile).mode & 0o777, 0o600);
    const keyResult = manager.verifyManifestSignature(fixture.signed);
    assert.equal(keyResult.status, "revoked");
    assert.equal(keyResult.revoked, true);
    assert.match(keyResult.reason, /泄露/);

    manager.removeRevocation({ keyId: fixture.keyInfo.keyId });
    assert.equal(manager.verifyManifestSignature(fixture.signed).status, "verified");
    const manifestRevoked = manager.addRevocation({
      manifestHash: fixture.inputHash,
      reason: "清单哈希已撤回"
    });
    assert.equal(manifestRevoked.added, true);
    const manifestResult = manager.verifyManifestSignature(fixture.signed);
    assert.equal(manifestResult.status, "revoked");
    assert.match(manifestResult.reason, /撤回/);

    manager.removeRevocation({ manifestHash: fixture.inputHash });
    const restarted = createComponentManager({ rootDirectory: root });
    assert.equal(restarted.verifyManifestSignature(fixture.signed).status, "verified");
    restarted.addRevocation({
      manifestHash: fixture.inputHash,
      reason: "持久化验证"
    });
    const reloaded = createComponentManager({ rootDirectory: root });
    assert.equal(reloaded.listRevocations().revocations.length, 1);
    assert.equal(reloaded.verifyManifestSignature(fixture.signed).status, "revoked");
    assert.equal(
      verifyManifestSignature(
        fixture.unsigned,
        [],
        {
          revocations: [{
            manifestHash: manifestHash(fixture.unsigned),
            reason: "未签名清单撤回"
          }]
        }
      ).status,
      "revoked"
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("legacy unsigned manifests remain compatible and revoked/expired signed installs fail closed", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-legacy-sig-"));
  try {
    const manager = createComponentManager({ rootDirectory: root });
    const legacy = {
      source: "legacy-offline",
      components: {
        browser: {
          version: "1.0.0",
          archive: "browser.zip",
          target: "serve/browser",
          sha256: "2".repeat(64)
        }
      }
    };
    assert.equal(manager.verifyManifestSignature(legacy).status, "unsigned");
    const fixture = signedManifestFixture();
    manager.addTrustedKey(fixture.publicKeyPem);
    assert.equal(manager.verifyManifestSignature(fixture.signed).status, "verified");
    manager.removeTrustedKey(fixture.keyInfo.keyId);
    const revokedFixture = signedManifestFixture();
    manager.addTrustedKey(revokedFixture.publicKeyPem);
    manager.addRevocation({
      manifestHash: revokedFixture.inputHash,
      reason: "测试失败关闭"
    });
    assert.throws(
      () => manager.install(revokedFixture.signed),
      (error) => error?.code === "SIGNATURE_REVOKED" &&
        /吊销/.test(error.message)
    );
    const expired = signedManifestFixture();
    manager.addTrustedKey(expired.publicKeyPem);
    const originalSignature = expired.signed.signature;
    const expiredSignature = {
      ...originalSignature,
      expiresAt: Date.UTC(2001, 0, 1)
    };
    const expiredSigned = { ...expired.unsigned, signature: expiredSignature };
    assert.equal(manager.verifyManifestSignature(expiredSigned).status, "expired");
    assert.throws(
      () => manager.install(expiredSigned),
      (error) => error?.code === "SIGNATURE_EXPIRED" &&
        /过期/.test(error.message)
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("trusted key expiry and corrupt revocation store fail closed", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-expiry-key-"));
  try {
    const fixture = signedManifestFixture();
    const manager = createComponentManager({ rootDirectory: root });
    manager.addTrustedKey(fixture.publicKeyPem, {
      expiresAt: Date.UTC(2030, 0, 1)
    });
    const storedTrust = JSON.parse(
      fs.readFileSync(manager.paths.trustedKeysFile, "utf8")
    );
    storedTrust.keys[0].expiresAt = new Date(Date.UTC(2001, 0, 1)).toISOString();
    fs.writeFileSync(
      manager.paths.trustedKeysFile,
      JSON.stringify(storedTrust),
      "utf8"
    );
    const expiredKey = createComponentManager({ rootDirectory: root })
      .verifyManifestSignature(fixture.signed);
    assert.equal(expiredKey.status, "expired");
    assert.equal(expiredKey.expiresAt, new Date(Date.UTC(2001, 0, 1)).toISOString());

    const activeFixture = signedManifestFixture();
    manager.addTrustedKey(activeFixture.publicKeyPem);
    fs.writeFileSync(
      manager.paths.revocationsFile,
      "{invalid-json",
      "utf8"
    );
    const failedClosed = manager.verifyManifestSignature(activeFixture.signed);
    assert.equal(failedClosed.status, "invalid");
    assert.match(failedClosed.reason, /吊销列表/);
    assert.throws(
      () => manager.addRevocation({
        keyId: activeFixture.keyInfo.keyId,
        reason: "损坏列表测试"
      }),
      /吊销列表/
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("revocation IPC and component center UI controls are wired end to end", () => {
  const main = fs.readFileSync(
    path.join(__dirname, "..", "src", "main.cjs"),
    "utf8"
  );
  const preload = fs.readFileSync(
    path.join(__dirname, "..", "src", "preload.cjs"),
    "utf8"
  );
  const components = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "components.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "components.css"),
    "utf8"
  );
  assert.match(main, /orbit:components-revocations/);
  assert.match(main, /orbit:components-add-revocation/);
  assert.match(main, /orbit:components-remove-revocation/);
  assert.match(main, /verifyManifestSignature/);
  assert.match(preload, /listRevocations/);
  assert.match(preload, /addRevocation/);
  assert.match(preload, /removeRevocation/);
  assert.match(components, /data-component-revocations/);
  assert.match(components, /data-component-action="add-revocation"/);
  assert.match(components, /data-component-action="remove-revocation"/);
  assert.match(components, /signature-expired|expired/);
  assert.match(components, /signatureStatusLabel/);
  assert.match(css, /\.component-revocation-panel\s*\{/);
  assert.match(css, /\.component-revocation-form\s*\{/);
  assert.match(css, /\.component-revocation-error\s*\{/);
});
