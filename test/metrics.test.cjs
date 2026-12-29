const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const test = require("node:test");
const {
  REFRESH_INFO_COMMAND,
  parseRefreshInfo
} = require("../src/local-service.cjs");

test("refresh metrics parse multiple disks and keep the root summary compatible", () => {
  const parsed = parseRefreshInfo([
    "OS=Linux",
    "KERNEL=6.8.0-test",
    "UPTIME=12345",
    "CORES=8",
    "MEM=61",
    "DISK=47",
    "PROCS=133",
    "CPU=22",
    "DISK_ITEM=/dev/sda1|104857600|49283072|52428800|47|/",
    "DISK_ITEM=/dev/sdb1|209715200|157286400|52428800|75|/data",
    "DISK_ITEM=/dev/sda1|104857600|49283072|52428800|47|/",
    "DISK_ITEM=bad|0|0|0|0|/bad",
    "DISK_ITEM=/dev/sdc1|1024|512|512|50|/mnt/my disk"
  ].join("\n"));
  assert.equal(parsed.cpu, 22);
  assert.equal(parsed.kernel, "6.8.0-test");
  assert.equal(parsed.cpuCores, 8);
  assert.equal(parsed.memory, 61);
  assert.equal(parsed.disk, 47);
  assert.equal(parsed.metricsVersion, 2);
  assert.equal(parsed.disks.length, 3);
  assert.deepEqual(
    parsed.disks.map((disk) => disk.mount),
    ["/", "/data", "/mnt/my disk"]
  );
  assert.equal(parsed.disks[0].device, "/dev/sda1");
  assert.equal(parsed.disks[0].totalBytes, 104857600 * 1024);
  assert.equal(parsed.disks[0].usedBytes, 49283072 * 1024);
  assert.equal(parsed.disks[0].availableBytes, 52428800 * 1024);
  assert.equal(parsed.disks[1].percent, 75);
  assert.equal(parsed.disks[2].percent, 50);
});

test("macOS data volume is used as the primary disk while keeping mount details", () => {
  const parsed = parseRefreshInfo([
    "OS=Darwin",
    "KERNEL=24.6.0",
    "CORES=12",
    "MEM=58",
    "DISK=26",
    "CPU=13",
    "DISK_ITEM=/dev/disk1s1s1|244810132|10998236|32405672|26|/",
    "DISK_ITEM=/dev/disk1s4|244810132|190187168|32405672|86|/System/Volumes/Data",
    "DISK_ITEM=/dev/disk1s2|244810132|6460316|32405672|17|/System/Volumes/Preboot"
  ].join("\n"));
  assert.equal(parsed.disk, 86);
  assert.deepEqual(
    parsed.disks.map((disk) => disk.mount),
    ["/", "/System/Volumes/Data", "/System/Volumes/Preboot"]
  );
});

test("legacy refresh output without disk items remains compatible", () => {
  const parsed = parseRefreshInfo([
    "OS=Linux",
    "KERNEL=6.1",
    "CORES=4",
    "MEM=30",
    "DISK=47",
    "CPU=12"
  ].join("\n"));
  assert.equal(parsed.disk, 47);
  assert.deepEqual(parsed.disks, []);
  assert.equal(parsed.metricsVersion, 2);
});

test("refresh command samples real CPU utilization and collects disk mounts", () => {
  assert.match(REFRESH_INFO_COMMAND, /\/proc\/stat/);
  assert.match(REFRESH_INFO_COMMAND, /sleep 0\.3/);
  assert.match(REFRESH_INFO_COMMAND, /top -l 2 -n 0 -s 1/);
  assert.match(REFRESH_INFO_COMMAND, /ps -A -o %cpu=/);
  assert.match(REFRESH_INFO_COMMAND, /cores/);
  assert.match(REFRESH_INFO_COMMAND, /df -Pk/);
  assert.match(REFRESH_INFO_COMMAND, /DISK_ITEM=/);
  assert.doesNotMatch(REFRESH_INFO_COMMAND, /s>100/);
  assert.doesNotThrow(() => {
    execFileSync("/bin/sh", ["-n", "-c", REFRESH_INFO_COMMAND], {
      stdio: "ignore"
    });
  });
});
