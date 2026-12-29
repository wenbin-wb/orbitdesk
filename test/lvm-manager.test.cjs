const assert = require("node:assert/strict");
const test = require("node:test");
const {
  buildLvmInventoryCommand,
  parseLvmInventory,
  normalizeLvmActionRequest,
  buildLvmActionCommand
} = require("../src/remote-system.cjs");

function inventoryFixture() {
  return [
    "__OD_LVM_TOOLS__",
    "pvs=1",
    "vgs=1",
    "lvs=1",
    "cryptsetup=1",
    "blockdev=1",
    "lsblk=1",
    "__OD_LVM_PVS__",
    "/dev/sdb|data_vg|1073741824|536870912|a--",
    "/dev/sdc||2147483648|2147483648|a--",
    "bad-device|vg|1|1|a--",
    "__OD_LVM_VGS__",
    "data_vg|1|1|1073741824|536870912|wz--n-",
    "../bad|1|0|1|1|wz--n-",
    "__OD_LVM_LVS__",
    "work|data_vg|/dev/data_vg/work|1073741824|42.5|-wi-a-----",
    "bad;name|data_vg|/dev/data_vg/bad|1|1|-wi-a-----",
    "__OD_LVM_BLOCKS__",
    'NAME="sdb" KNAME="sdb" PKNAME="" TYPE="disk" FSTYPE="LVM2_member" SIZE="1073741824" MOUNTPOINT=""',
    'NAME="sdd" KNAME="sdd" PKNAME="" TYPE="disk" FSTYPE="crypto_LUKS" SIZE="536870912" MOUNTPOINT=""',
    'NAME="sdd_crypt" KNAME="dm-0" PKNAME="sdd" TYPE="crypt" FSTYPE="ext4" SIZE="536870912" MOUNTPOINT="/mnt/secure"'
  ].join("\n");
}

test("LVM inventory parser normalizes PV/VG/LV/LUKS and skips hostile rows", () => {
  const inventory = parseLvmInventory(inventoryFixture());
  assert.equal(inventory.ok, true);
  assert.equal(inventory.availableTools.pvs, true);
  assert.equal(inventory.availableTools.cryptsetup, true);
  assert.equal(inventory.pvs.length, 2);
  assert.deepEqual(inventory.pvs[0], {
    device: "/dev/sdb",
    vg: "data_vg",
    sizeBytes: 1073741824,
    freeBytes: 536870912,
    attr: "a--"
  });
  assert.equal(inventory.pvs[1].vg, "");
  assert.equal(inventory.vgs.length, 1);
  assert.equal(inventory.vgs[0].lvCount, 1);
  assert.equal(inventory.lvs.length, 1);
  assert.equal(inventory.lvs[0].path, "/dev/data_vg/work");
  assert.equal(inventory.lvs[0].dataPercent, 42.5);
  assert.deepEqual(
    inventory.luks.map((entry) => entry.kind),
    ["device", "mapping"]
  );
  assert.equal(inventory.luks[1].path, "/dev/mapper/sdd_crypt");
  assert.equal(inventory.mounts[0].mountpoint, "/mnt/secure");
  assert.equal(JSON.stringify(inventory).includes("\u001b"), false);
});

test("LVM inventory falls back to lsblk and reports missing tools safely", () => {
  const stdout = [
    "__OD_LVM_TOOLS__",
    "pvs=0",
    "vgs=0",
    "lvs=0",
    "cryptsetup=0",
    "lsblk=1",
    "__OD_LVM_PVS__",
    "__OD_LVM_VGS__",
    "__OD_LVM_LVS__",
    "__OD_LVM_BLOCKS__",
    'NAME="sdb" KNAME="sdb" PKNAME="" TYPE="disk" FSTYPE="LVM2_member" SIZE="2048" MOUNTPOINT=""',
    'NAME="vg-lv" KNAME="dm-1" PKNAME="sdb" TYPE="lvm" FSTYPE="" SIZE="1024" MOUNTPOINT=""',
    'NAME="nvme0n1p3" KNAME="nvme0n1p3" PKNAME="nvme0n1" TYPE="part" FSTYPE="crypto_LUKS" SIZE="4096" MOUNTPOINT=""'
  ].join("\n");
  const inventory = parseLvmInventory(stdout);
  assert.equal(inventory.availableTools.pvs, false);
  assert.equal(inventory.pvs[0].device, "/dev/sdb");
  assert.equal(inventory.lvs[0].path, "/dev/mapper/vg-lv");
  assert.equal(inventory.luks[0].kind, "device");
  assert.equal(inventory.warnings.some((warning) => /lsblk/.test(warning)), true);
  assert.equal(inventory.warnings.some((warning) => /cryptsetup/.test(warning)), true);
  const command = buildLvmInventoryCommand();
  assert.match(command, /__OD_LVM_TOOLS__/);
  assert.match(command, /pvs --noheadings/);
  assert.match(command, /LC_ALL=C pvs/);
});

test("LVM action validation rejects unsafe devices, names and templates", () => {
  assert.deepEqual(normalizeLvmActionRequest({
    action: "pv-create",
    device: "/dev/sdb1"
  }), { action: "pvCreate", device: "/dev/sdb1" });
  assert.equal(normalizeLvmActionRequest({
    action: "VG_CREATE",
    name: "data_vg",
    devices: "/dev/sdb /dev/sdc"
  }).devices.length, 2);
  assert.deepEqual(normalizeLvmActionRequest({
    action: "lvExtend",
    vg: "vg0",
    lv: "data",
    size: "128",
    resizeFilesystem: true
  }), {
    action: "lvExtend",
    vg: "vg0",
    lv: "data",
    sizeMiB: 128,
    resizeFilesystem: true
  });
  const invalid = [
    [{ action: "pvCreate", device: "/dev/../etc/passwd" }, /设备/],
    [{ action: "pvCreate", device: "/dev/null" }, /设备/],
    [{ action: "pvCreate", device: "/dev/sdb;rm -rf /" }, /设备/],
    [{ action: "vgCreate", name: "../vg", devices: ["/dev/sdb"] }, /卷组名/],
    [{ action: "vgCreate", name: "vg0", devices: [] }, /设备列表/],
    [{ action: "lvCreate", vg: "vg0", lv: "data", sizeMiB: 63 }, /64/],
    [{ action: "lvCreate", vg: "vg0", lv: "data", sizeMiB: 16777217 }, /64/],
    [{ action: "luksFormat", device: "/dev/sdb", passphrase: "short" }, /口令/],
    [{ action: "luksOpen", device: "/dev/sdb", mappingName: "-bad", passphrase: "12345678" }, /映射名/],
    [{ action: "unknown" }, /不支持/]
  ];
  for (const [input, pattern] of invalid) {
    assert.throws(() => normalizeLvmActionRequest(input), pattern);
  }
});

test("LVM and LUKS action commands include guarded preflights and safe stdin handling", () => {
  const actions = [
    ["pvCreate", { device: "/dev/sdb" }],
    ["vgCreate", { name: "data_vg", devices: ["/dev/sdb", "/dev/sdc"] }],
    ["lvCreate", { vg: "data_vg", lv: "work", sizeMiB: 1024 }],
    ["lvExtend", { vg: "data_vg", lv: "work", sizeMiB: 256, resizeFilesystem: true }],
    ["lvRemove", { vg: "data_vg", lv: "work" }],
    ["vgRemove", { name: "data_vg" }],
    ["pvRemove", { device: "/dev/sdb" }],
    ["luksFormat", { device: "/dev/sdd", passphrase: "pass word 123" }],
    ["luksOpen", { device: "/dev/sdd", mappingName: "secure", passphrase: "pass word 123" }],
    ["luksClose", { mappingName: "secure" }]
  ];
  for (const [action, payload] of actions) {
    const built = buildLvmActionCommand(action, payload);
    assert.equal(built.ok, true);
    assert.equal(built.action, action);
    assert.equal(typeof built.command, "string");
    assert.match(built.command, /OrbitDesk:/);
    assert.equal(built.command.includes("pass word 123"), false);
    assert.match(built.confirmationLabel, /LVM|LUKS|卷|物理卷|逻辑卷|映射/);
    const syntax = require("node:child_process").spawnSync("/bin/bash", ["-n"], {
      input: built.command,
      encoding: "utf8"
    });
    assert.equal(syntax.status, 0, `${action}: ${syntax.stderr}`);
  }
  const pv = buildLvmActionCommand("pvCreate", { device: "/dev/sdb" });
  assert.match(pv.command, /block device not found/);
  assert.match(pv.command, /device is mounted/);
  assert.match(pv.command, /device is already an LVM physical volume/);
  assert.match(pv.command, /existing_sig/);
  const lvRemove = buildLvmActionCommand("lvRemove", { vg: "data_vg", lv: "work" });
  assert.match(lvRemove.command, /refusing to modify root logical volume/);
  assert.match(lvRemove.command, /logical volume is mounted/);
  assert.match(lvRemove.command, /lvremove --yes/);
  const vgRemove = buildLvmActionCommand("vgRemove", { name: "data_vg" });
  assert.match(vgRemove.command, /still contains logical volumes/);
  assert.match(vgRemove.command, /refusing to remove volume group containing root/);
  const format = buildLvmActionCommand("luksFormat", {
    device: "/dev/sdd",
    passphrase: "pass word 123"
  });
  assert.match(format.command, /cryptsetup luksFormat --batch-mode --type luks2 --key-file -/);
  assert.equal(format.stdin, "pass word 123\n");
  assert.equal(format.stdinText, "pass word 123\n");
  assert.equal(format.stdinMode, "luks-passphrase");
  assert.equal(format.destructive, true);
  const open = buildLvmActionCommand("luksOpen", {
    device: "/dev/sdd",
    mappingName: "secure",
    passphrase: "12345678"
  });
  assert.equal(open.stdin, "12345678\n");
  assert.match(open.command, /cryptsetup isLuks/);
  const close = buildLvmActionCommand("luksClose", { mappingName: "secure" });
  assert.equal(close.stdin, undefined);
  assert.match(close.command, /refusing to close root LUKS mapping/);
});
