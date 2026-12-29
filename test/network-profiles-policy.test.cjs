const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { spawnSync } = require("node:child_process");
const remoteSystem = require("../src/remote-system.cjs");
const { createLocalService } = require("../src/local-service.cjs");

function assertShellSyntax(command) {
  const result = spawnSync("/bin/sh", ["-n"], {
    input: command,
    encoding: "utf8"
  });
  assert.equal(result.status, 0, result.stderr);
}

function profileOutput(profiles) {
  const lines = ["__OD_NETWORK_PROFILE_MARKER__"];
  for (const profile of profiles) {
    lines.push(`__OD_NETWORK_PROFILE_BEGIN__=${profile.id}`);
    for (const key of [
      "name",
      "description",
      "backend",
      "interfaceName",
      "mode",
      "address",
      "prefix",
      "gateway",
      "dns",
      "createdAt",
      "updatedAt"
    ]) {
      lines.push(`${key}=${profile[key] ?? ""}`);
    }
    lines.push("__OD_NETWORK_PROFILE_ITEM_END__");
  }
  lines.push("__OD_NETWORK_PROFILE_END__");
  return lines.join("\n");
}

test("network profiles validate inputs and generate safe create/list/delete commands", () => {
  const profile = remoteSystem.normalizeNetworkProfile({
    name: "Office LAN",
    description: "  static   office  ",
    backend: "networkmanager",
    interface: "eth0",
    mode: "static",
    address: "10.0.0.20",
    prefix: 24,
    gateway: "10.0.0.1",
    dns: "1.1.1.1, 8.8.8.8"
  });
  assert.equal(profile.description, "static office");
  assert.deepEqual(profile.dns, ["1.1.1.1", "8.8.8.8"]);
  assert.match(remoteSystem.networkProfileHash(profile), /^[0-9a-f]{64}$/);

  const created = remoteSystem.buildNetworkProfileCreateCommand({
    ...profile,
    id: "np-office-01"
  });
  assert.equal(created.id, "np-office-01");
  assert.match(created.command, /__OD_NETWORK_PROFILE_CREATED__/);
  assert.match(created.command, /chmod 700/);
  assert.match(created.command, /profile limit reached/);
  assertShellSyntax(created.command);
  assertShellSyntax(remoteSystem.buildNetworkProfilesListCommand());
  assertShellSyntax(remoteSystem.buildNetworkProfilesDeleteCommand("np-office-01"));

  assert.throws(() => remoteSystem.normalizeNetworkProfile({
    ...profile,
    name: "bad; name"
  }), /名称无效/);
  assert.throws(() => remoteSystem.buildNetworkProfilesDeleteCommand("../escape"), /标识无效/);
});

test("network profile list parser normalizes profiles and ignores malformed entries", () => {
  const parsed = remoteSystem.parseNetworkProfiles(profileOutput([
    {
      id: "np-office-01",
      name: "Office LAN",
      description: "static office",
      backend: "networkmanager",
      interfaceName: "eth0",
      mode: "static",
      address: "10.0.0.20",
      prefix: "24",
      gateway: "10.0.0.1",
      dns: "1.1.1.1 8.8.8.8",
      createdAt: "1798192496",
      updatedAt: "1798192496"
    },
    {
      id: "np-malformed-1",
      name: "broken",
      backend: "networkmanager",
      interfaceName: "eth0",
      mode: "static",
      address: "bad-address",
      prefix: "24"
    }
  ]));
  assert.equal(parsed.profiles.length, 1);
  assert.equal(parsed.profiles[0].id, "np-office-01");
  assert.equal(parsed.profiles[0].interfaceName, "eth0");
  assert.match(parsed.profiles[0].hash, /^[0-9a-f]{64}$/);
  assert.equal(parsed.total, 1);
  assert.throws(() => remoteSystem.parseNetworkProfiles("plain output"), /格式无效/);
});

test("batch route policy validates, deduplicates and expands safe route commands", () => {
  const policy = remoteSystem.buildRoutePolicyCommand({
    mode: "replace",
    persist: false,
    routes: [
      {
        destination: "10.10.0.0/16",
        gateway: "10.0.0.1",
        device: "eth0",
        metric: 100
      },
      {
        destination: "default",
        gateway: "10.0.0.254"
      }
    ]
  });
  assert.equal(policy.mode, "replace");
  assert.equal(policy.commands.length, 2);
  assert.match(policy.commands[0].command, /ip route replace/);
  assert.match(policy.commands[1].command, /ip route replace 'default'/);
  const deleted = remoteSystem.buildRoutePolicyCommand({
    mode: "delete",
    routes: [{
      destination: "10.10.0.0/16",
      gateway: "10.0.0.1",
      device: "eth0"
    }]
  });
  assert.match(deleted.commands[0].command, /ip route del/);
  assert.throws(() => remoteSystem.buildRoutePolicyCommand({
    routes: [
      { destination: "10.0.0.0/8", gateway: "10.0.0.1", device: "eth0" },
      { destination: "10.0.0.0/8", gateway: "10.0.0.1", device: "eth0" }
    ]
  }), /重复路由/);
  assert.throws(() => remoteSystem.buildRoutePolicyCommand({
    routes: []
  }), /1–64/);
  assert.throws(() => remoteSystem.buildRoutePolicyCommand({
    routes: Array.from({ length: 65 }, (_, index) => ({
      destination: `10.${index}.0.0/16`,
      gateway: "10.0.0.1",
      device: "eth0"
    }))
  }), /1–64/);
});

test("network profile and route policy routes enforce confirmation and report batch partial failures", async () => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-network-policy-"));
  let token = "";
  const commands = [];
  const fakeSsh = {
    async runCommand(_machine, command) {
      commands.push(command);
      if (command.includes("__OD_NETWORK_PROFILE_CREATED__")) {
        return {
          ok: true,
          exitCode: 0,
          stdout: "__OD_NETWORK_PROFILE_CREATED__=np-office-01",
          stderr: "",
          timedOut: false,
          durationMs: 2
        };
      }
      if (command.includes("__OD_NETWORK_PROFILE_MARKER__")) {
        return {
          ok: true,
          exitCode: 0,
          stdout: profileOutput([{
            id: "np-office-01",
            name: "Office LAN",
            description: "static office",
            backend: "networkmanager",
            interfaceName: "eth0",
            mode: "static",
            address: "10.0.0.20",
            prefix: "24",
            gateway: "10.0.0.1",
            dns: "1.1.1.1",
            createdAt: "1798192496",
            updatedAt: "1798192496"
          }]),
          stderr: "",
          timedOut: false,
          durationMs: 2
        };
      }
      if (command.includes("__OD_NETWORK_PROFILE_DELETED__")) {
        return {
          ok: true,
          exitCode: 0,
          stdout: "__OD_NETWORK_PROFILE_DELETED__=np-office-01",
          stderr: "",
          timedOut: false,
          durationMs: 2
        };
      }
      if (command.includes("10.20.0.0/16")) {
        return {
          ok: false,
          exitCode: 1,
          stdout: "",
          stderr: "route exists",
          timedOut: false,
          durationMs: 2
        };
      }
      return {
        ok: true,
        exitCode: 0,
        stdout: "__OD_BACKEND__=temporary\n",
        stderr: "",
        timedOut: false,
        durationMs: 2
      };
    }
  };
  const service = createLocalService({ dataDir, sshBackend: fakeSsh });
  const ports = await service.start(0);
  token = ports.accessToken;
  const post = async (route, body = {}) => {
    const response = await fetch(`http://127.0.0.1:${ports.multiPort}${route}`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Orbit-Token": token
      },
      body: JSON.stringify(body)
    });
    return response.json();
  };
  try {
    const added = await post("/node/add", {
      name: "Network Policy Node",
      ip: "192.0.2.90",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    const id = added.data.id;
    const profilePayload = {
      id,
      name: "Office LAN",
      description: "static office",
      backend: "networkmanager",
      interface: "eth0",
      mode: "static",
      address: "10.0.0.20",
      prefix: 24,
      gateway: "10.0.0.1",
      dns: ["1.1.1.1"]
    };
    const unconfirmedProfile = await post("/node/system/networkProfileCreate", profilePayload);
    assert.equal(unconfirmedProfile.code, 400);
    const created = await post("/node/system/networkProfileCreate", {
      ...profilePayload,
      confirm: true
    });
    assert.equal(created.code, 200);
    assert.equal(created.data.ok, true);
    assert.equal(created.data.profile.name, "Office LAN");

    const listed = await post("/node/system/networkProfiles", { id });
    assert.equal(listed.code, 200);
    assert.equal(listed.data.profiles.length, 1);
    assert.equal(listed.data.profiles[0].interfaceName, "eth0");

    const unconfirmedDelete = await post("/node/system/networkProfileDelete", {
      id,
      profileId: "np-office-01"
    });
    assert.equal(unconfirmedDelete.code, 400);
    const deleted = await post("/node/system/networkProfileDelete", {
      id,
      profileId: "np-office-01",
      confirm: true
    });
    assert.equal(deleted.data.ok, true);

    const unconfirmedBatch = await post("/node/system/routeBatch", {
      id,
      mode: "replace",
      routes: [{ destination: "10.0.0.0/8", gateway: "10.0.0.1", device: "eth0" }]
    });
    assert.equal(unconfirmedBatch.code, 400);
    const batch = await post("/node/system/routeBatch", {
      id,
      mode: "replace",
      persist: false,
      confirm: true,
      routes: [
        { destination: "10.0.0.0/8", gateway: "10.0.0.1", device: "eth0" },
        { destination: "10.20.0.0/16", gateway: "10.0.0.1", device: "eth0" }
      ]
    });
    assert.equal(batch.code, 200);
    assert.equal(batch.data.ok, false);
    assert.equal(batch.data.total, 2);
    assert.equal(batch.data.succeeded, 1);
    assert.equal(batch.data.failed, 1);
    assert.equal(batch.data.results[1].destination, "10.20.0.0/16");
    assert.match(batch.data.results[1].error, /route exists/);
  } finally {
    await ports.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
  }
});
