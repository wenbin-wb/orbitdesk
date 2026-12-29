const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

async function request(port, token, route, body = {}) {
  const response = await fetch(`http://127.0.0.1:${port}${route}`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "X-Orbit-Token": token
    },
    body: JSON.stringify(body)
  });
  return response.json();
}

function inventoryOutput() {
  return [
    "__OD_LVM_TOOLS__",
    "pvs=1",
    "vgs=1",
    "lvs=1",
    "cryptsetup=1",
    "blockdev=1",
    "lsblk=1",
    "__OD_LVM_PVS__",
    "/dev/sdb|data_vg|2147483648|1073741824|a--",
    "__OD_LVM_VGS__",
    "data_vg|1|1|2147483648|1073741824|wz--n-",
    "__OD_LVM_LVS__",
    "work|data_vg|/dev/data_vg/work|1073741824|20.5|-wi-a-----",
    "__OD_LVM_BLOCKS__",
    'NAME="sdb" KNAME="sdb" PKNAME="" TYPE="disk" FSTYPE="LVM2_member" SIZE="2147483648" MOUNTPOINT=""',
    'NAME="work" KNAME="dm-0" PKNAME="sdb" TYPE="lvm" FSTYPE="ext4" SIZE="1073741824" MOUNTPOINT="/srv/data"'
  ].join("\n");
}

async function addNode(port, token, overrides = {}) {
  const result = await request(port, token, "/node/add", {
    name: "Storage Node",
    ip: "192.0.2.90",
    port: 22,
    userName: "root",
    authType: "password",
    authValue: "ssh-secret",
    ...overrides
  });
  assert.equal(result.code, 200);
  return result.data.id;
}

test("local service exposes guarded LVM inventory and action routes", async (context) => {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-lvm-route-"));
  context.after(() => fs.rmSync(dataDir, { recursive: true, force: true }));
  const previousDebug = process.env.ORBITDESK_DEBUG;
  process.env.ORBITDESK_DEBUG = "1";
  context.after(() => {
    if (previousDebug === undefined) delete process.env.ORBITDESK_DEBUG;
    else process.env.ORBITDESK_DEBUG = previousDebug;
  });
  const calls = [];
  let failCommand = "";
  const service = createLocalService({
    dataDir,
    sshBackend: {
      async runCommand(machine, command, options = {}) {
        calls.push({ machine, command, options });
        if (failCommand && command.includes(failCommand)) {
          return {
            ok: false,
            exitCode: 1,
            stdout: "",
            stderr: "OrbitDesk: device is mounted",
            timedOut: false,
            durationMs: 4
          };
        }
        if (command.includes("__OD_LVM_TOOLS__")) {
          return {
            ok: true,
            exitCode: 0,
            stdout: inventoryOutput(),
            stderr: "",
            timedOut: false,
            durationMs: 8
          };
        }
        return {
          ok: true,
          exitCode: 0,
          stdout: "__OD_LVM_ACTION_OK__",
          stderr: "",
          timedOut: false,
          durationMs: 6
        };
      },
      async validateSudoPassword() {
        return { ok: true, error: "" };
      }
    }
  });
  const ports = await service.start(0);
  context.after(() => ports.close());
  const token = ports.accessToken;
  const rootNodeId = await addNode(ports.multiPort, token);
  const sudoNodeId = await addNode(ports.multiPort, token, {
    name: "Non-root Storage Node",
    ip: "192.0.2.91",
    userName: "ops"
  });

  const inventory = await request(
    ports.multiPort,
    token,
    "/node/system/lvm",
    { id: rootNodeId }
  );
  assert.equal(inventory.code, 200);
  assert.equal(inventory.data.ok, true);
  assert.equal(inventory.data.availableTools.pvs, true);
  assert.equal(inventory.data.pvs.length, 1);
  assert.equal(inventory.data.lvs[0].path, "/dev/data_vg/work");
  assert.equal(inventory.data.mounts[0].mountpoint, "/srv/data");
  assert.equal(calls[0].command.includes("__OD_LVM_TOOLS__"), true);

  const denied = await request(
    ports.multiPort,
    token,
    "/node/system/lvmAction",
    { id: rootNodeId, action: "pvCreate", device: "/dev/sdb" }
  );
  assert.equal(denied.code, 400);
  assert.match(denied.msg || denied.message || "", /确认/);
  assert.equal(calls.length, 1);

  const invalid = await request(
    ports.multiPort,
    token,
    "/node/system/lvmAction",
    {
      id: rootNodeId,
      confirm: true,
      action: "pvCreate",
      device: "/dev/sdb; touch /tmp/pwn"
    }
  );
  assert.equal(invalid.code, 400);
  assert.equal(calls.length, 1);

  const pvCreate = await request(
    ports.multiPort,
    token,
    "/node/system/lvmAction",
    { id: rootNodeId, confirm: true, action: "pvCreate", device: "/dev/sdb" }
  );
  assert.equal(pvCreate.code, 200);
  assert.equal(pvCreate.data.ok, true);
  assert.equal(pvCreate.data.action, "pvCreate");
  assert.equal(pvCreate.data.destructive, true);
  assert.match(calls.at(-1).command, /pvcreate --yes/);
  assert.equal(calls.at(-1).options.stdinText, undefined);

  const luksFormat = await request(
    ports.multiPort,
    token,
    "/node/system/lvmAction",
    {
      id: rootNodeId,
      confirm: true,
      action: "luksFormat",
      device: "/dev/sdd",
      passphrase: "LUKS-Secret-123"
    }
  );
  assert.equal(luksFormat.code, 200);
  assert.equal(luksFormat.data.ok, true);
  assert.equal(calls.at(-1).command.includes("LUKS-Secret-123"), false);
  assert.equal(calls.at(-1).options.stdinText, "LUKS-Secret-123\n");
  assert.equal(JSON.stringify(luksFormat).includes("LUKS-Secret-123"), false);

  await request(
    ports.multiPort,
    token,
    "/node/sudoPassword/save",
    { id: sudoNodeId, password: "Sudo-Secret-42" }
  );
  const sudoLuksOpen = await request(
    ports.multiPort,
    token,
    "/node/system/lvmAction",
    {
      id: sudoNodeId,
      confirm: true,
      action: "luksOpen",
      device: "/dev/sdd1",
      mappingName: "secure",
      passphrase: "LUKS-Pass-456"
    }
  );
  assert.equal(sudoLuksOpen.code, 200);
  assert.equal(sudoLuksOpen.data.ok, true);
  const sudoCall = calls.at(-1);
  assert.match(sudoCall.command, /sudo -S -p '' sh -c/);
  assert.match(sudoCall.command, /cryptsetup open --type luks --key-file -/);
  assert.equal(sudoCall.command.includes("Sudo-Secret-42"), false);
  assert.equal(sudoCall.command.includes("LUKS-Pass-456"), false);
  assert.equal(
    sudoCall.options.stdinText,
    "Sudo-Secret-42\nLUKS-Pass-456\n"
  );
  assert.equal(JSON.stringify(sudoLuksOpen).includes("Sudo-Secret-42"), false);
  assert.equal(JSON.stringify(sudoLuksOpen).includes("LUKS-Pass-456"), false);
  const requestLog = fs.readFileSync(
    path.join(dataDir, "orbit-requests.log"),
    "utf8"
  );
  assert.equal(requestLog.includes("LUKS-Secret-123"), false);
  assert.equal(requestLog.includes("LUKS-Pass-456"), false);
  assert.equal(requestLog.includes("Sudo-Secret-42"), false);

  failCommand = "pvcreate";
  const failed = await request(
    ports.multiPort,
    token,
    "/node/system/lvmAction",
    { id: rootNodeId, confirm: true, action: "pvCreate", device: "/dev/sdb" }
  );
  assert.equal(failed.code, 200);
  assert.equal(failed.data.ok, false);
  assert.match(failed.data.error, /device is mounted/);
  failCommand = "";
});
