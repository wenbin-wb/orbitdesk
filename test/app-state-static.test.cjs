const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const appSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "app.js"),
  "utf8"
);

function sourceBetween(startMarker, endMarker) {
  const start = appSource.indexOf(startMarker);
  const end = appSource.indexOf(endMarker, start);
  assert.ok(start >= 0 && end > start, `unable to locate ${startMarker}`);
  return appSource.slice(start, end);
}

test("task detail and log requests reject stale responses after navigation or modal changes", () => {
  assert.match(appSource, /taskDetailSeq: 0/);
  assert.match(appSource, /taskLogSeq: 0/);
  assert.match(appSource, /function invalidateTaskRequests\(\)/);
  assert.match(appSource, /state\.taskDetailSeq \+= 1/);
  assert.match(appSource, /state\.taskLogSeq \+= 1/);

  const openDetail = sourceBetween(
    "async function openTaskDetail(id)",
    "async function loadTaskLog("
  );
  assert.match(openDetail, /const detailSeq = \+\+state\.taskDetailSeq/);
  assert.match(openDetail, /detailSeq === state\.taskDetailSeq/);
  assert.match(openDetail, /String\(state\.modal\?\.taskId \|\| ""\) === taskId/);
  assert.match(openDetail, /if \(!stillCurrent\(\)\) return/);
  assert.match(openDetail, /state\.modal = \{\s*type: "task-detail",\s*loading: false,\s*taskId/);

  const loadLog = sourceBetween(
    "async function loadTaskLog(",
    "async function copyTaskLog()"
  );
  assert.match(loadLog, /const logSeq = \+\+state\.taskLogSeq/);
  assert.match(loadLog, /detailSeq === state\.taskDetailSeq/);
  assert.match(loadLog, /logSeq === state\.taskLogSeq/);
  assert.match(loadLog, /String\(taskId \|\| ""\) === activeTaskId/);
  assert.match(loadLog, /if \(!stillCurrent\(\)\) return/);

  const closeModal = sourceBetween("function closeModal()", "function openConfirm(");
  assert.match(closeModal, /invalidateTaskRequests\(\)/);
});

test("fleet probing has a service generation and resets cleanly on stop", () => {
  assert.match(appSource, /generation: 0/);
  assert.match(appSource, /function resetFleetProbeState\(\)/);
  assert.match(appSource, /Number\(state\.fleetStatus\?\.generation \|\| 0\) \+ 1/);

  const probe = sourceBetween(
    "async function probeMachineStatuses(",
    "function scheduleInitialFleetProbe()"
  );
  assert.match(probe, /const generation = state\.fleetStatus\.generation/);
  assert.match(probe, /generation !== state\.fleetStatus\.generation/);
  assert.match(probe, /if \(generation === state\.fleetStatus\.generation\)/);
  assert.match(probe, /queuedIds/);

  const stop = sourceBetween("async function performStopService(", "async function stopServiceFlow(");
  assert.match(stop, /resetFleetProbeState\(\)/);
  assert.match(stop, /state\.autoRefresh\.running = false/);

  const loadServers = sourceBetween("async function loadServersData(", "function probeUncheckedMachines()");
  assert.match(loadServers, /const generation = state\.fleetStatus\.generation/);
  assert.match(loadServers, /if \(generation !== state\.fleetStatus\.generation\) return false/);
});

test("automatic and manual probes share one mutex and queued probes are preserved", () => {
  const autoRefresh = sourceBetween(
    "async function runAutoRefreshTick()",
    "function scheduleAutoRefresh()"
  );
  assert.match(autoRefresh, /state\.fleetStatus\.running/);
  assert.match(autoRefresh, /probeMachineStatuses\(ids, \{ silent: true, background: true \}\)/);
  assert.match(autoRefresh, /generation === state\.fleetStatus\.generation/);

  const probe = sourceBetween(
    "async function probeMachineStatuses(",
    "function scheduleInitialFleetProbe()"
  );
  assert.match(probe, /if \(state\.fleetStatus\.running\)/);
  assert.match(probe, /state\.fleetStatus\.queuedIds = \[/);
  assert.match(probe, /state\.fleetStatus\.queuedIds\.splice\(0\)/);
});

test("offline metrics are not presented as live and imports trigger immediate probing", () => {
  const card = sourceBetween("function renderMachineCard(machine)", "function renderMachineTable(");
  assert.match(card, /return status === "online" \? Math\.max\(0, numeric\) : null/);

  const table = sourceBetween("function renderMachineTable(machines)", "function renderServersBody()");
  assert.match(table, /if \(machineDisplayState\(machine\) === "online"\) return/);
  assert.match(table, /return "--"/);

  assert.match(appSource, /function probeUncheckedMachines\(\)/);
  assert.equal((appSource.match(/void probeUncheckedMachines\(\)/g) || []).length >= 3, true);
  assert.match(appSource, /rebootState: item\.rebootState \|\| null/);
});
