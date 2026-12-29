const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const {
  machineStatusState,
  setMachineStatus
} = require("../src/local-service.cjs");

const appSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "app.js"),
  "utf8"
);
const serviceSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "local-service.cjs"),
  "utf8"
);

test("machine status helpers distinguish unchecked, online and offline states", () => {
  assert.equal(machineStatusState({}), "unchecked");
  assert.equal(
    machineStatusState({ online: false, updatedAt: Date.now() }),
    "unchecked"
  );
  assert.equal(
    machineStatusState({ statusState: "online", lastCheckedAt: Date.now(), online: true }),
    "online"
  );

  const machine = {};
  setMachineStatus(machine, "unchecked");
  assert.equal(machine.statusState, "unchecked");
  assert.equal(machine.online, false);
  assert.equal(machine.lastCheckedAt, null);

  setMachineStatus(machine, "offline", {
    latencyMs: 31.4,
    error: "connection refused"
  });
  assert.equal(machine.statusState, "offline");
  assert.equal(machine.online, false);
  assert.equal(machine.latencyMs, 31);
  assert.match(machine.refreshError, /connection refused/);
  assert.ok(machine.lastCheckedAt > 0);

  setMachineStatus(machine, "online", { latencyMs: 8, error: "" });
  assert.equal(machine.statusState, "online");
  assert.equal(machine.online, true);
  assert.equal(machine.refreshError, "");
});

test("renderer uses explicit machine status instead of configuration updatedAt", () => {
  assert.match(appSource, /function machineDisplayState\(machine\)/);
  assert.match(appSource, /statusState/);
  assert.match(appSource, /\["unchecked", "online", "offline"\]/);
  assert.match(appSource, /machineDisplayState\(machine\) === "online"/);
  assert.match(appSource, /function scheduleInitialFleetProbe\(\)/);
  assert.match(appSource, /initialProbeAttempted/);
  assert.match(appSource, /probeMachineStatuses\(pendingIds, \{ silent: true \}\)/);
  assert.match(appSource, /if \(firstPass\) return true/);
  assert.match(appSource, /queuedIds/);
  assert.match(appSource, /Number\(machine\.metricsVersion \|\| 0\) < 2/);
  assert.match(appSource, /loadServersData\(\{ skipInitialProbe: true \}\)/);
  assert.doesNotMatch(
    appSource,
    /const checked = Boolean\(machine\.lastCheckedAt \|\| machine\.updatedAt\)/
  );
  assert.doesNotMatch(appSource, /node\.online \? "is-online" : "is-idle"/);
});

test("local service persists probe timestamps and stored connection tests", () => {
  assert.match(serviceSource, /function setMachineStatus\(machine, status, details = \{\}\)/);
  assert.match(serviceSource, /machine\.lastCheckedAt = Number\(details\.checkedAt\)/);
  assert.match(serviceSource, /result\.statusState = stored\.statusState/);
  assert.match(serviceSource, /result\.lastCheckedAt = stored\.lastCheckedAt/);
  assert.match(serviceSource, /result\.refreshError = stored\.refreshError/);
  assert.match(serviceSource, /online: refreshed\.filter/);
  assert.match(serviceSource, /offline: refreshed\.filter/);
  assert.match(serviceSource, /autoRefresh: true/);
  assert.match(serviceSource, /autoRefreshConfigured: true/);
  assert.match(serviceSource, /migrateAutoRefreshDefault/);
});
