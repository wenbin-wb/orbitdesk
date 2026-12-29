const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

function loadSystemModule() {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const context = {
    window: {
      OrbitIcons: { get: () => "" }
    },
    document: {},
    navigator: {},
    console,
    setTimeout,
    clearTimeout,
    Date,
    Intl,
    URL,
    Blob
  };
  context.window.window = context.window;
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "desktop-system.js" });
  return context.window.OrbitDesktopSystem;
}

test("desktop system log filtering classifies levels, time ranges and keywords", () => {
  const system = loadSystemModule();
  const now = Date.parse("2026-12-27T12:00:00+08:00");
  const lines = [
    "2026-12-27T11:55:00+08:00 host sshd[123]: Failed password for root",
    "2026-12-27T11:20:00+08:00 host kernel: Warning: link is down",
    "2026-12-27T09:00:00+08:00 host systemd[1]: Started nginx service",
    "Dec 27 11:58:00 host kernel: error reading device",
    "without timestamp info line"
  ];
  const errors = system.filterLogEntries(lines, { level: "error" }, now);
  assert.equal(errors.length, 2);
  assert.equal(errors.every((entry) => entry.level === "error"), true);
  const recent = system.filterLogEntries(lines, { range: "15m", level: "all" }, now);
  assert.deepEqual(
    Array.from(recent, (entry) => entry.line),
    [
      "2026-12-27T11:55:00+08:00 host sshd[123]: Failed password for root",
      "Dec 27 11:58:00 host kernel: error reading device",
      "without timestamp info line"
    ]
  );
  const keyword = system.filterLogEntries(lines, { keyword: "NGINX" }, now);
  assert.equal(keyword.length, 1);
  assert.equal(keyword[0].level, "info");
  assert.equal(system.classifyLogLevel("warning: disk nearly full"), "warning");
});

test("desktop system timestamp parser supports journal ISO, syslog and last dates", () => {
  const system = loadSystemModule();
  const now = Date.parse("2026-12-27T12:00:00Z");
  assert.equal(
    system.parseLogTimestamp("2026-12-27T10:15:30+08:00 service event", now),
    Date.parse("2026-12-27T02:15:30Z")
  );
  const syslog = system.parseLogTimestamp("Dec 27 11:45:00 node sshd: accepted", now);
  assert.ok(Number.isFinite(syslog));
  const last = system.parseLogTimestamp(
    "root pts/0 10.0.0.5 Sun Dec 27 10:00 still logged in",
    now
  );
  assert.ok(Number.isFinite(last));
  assert.equal(system.parseLogTimestamp("plain line", now), null);
});

test("desktop system log masking hides addresses and credentials without timestamp drift", () => {
  const system = loadSystemModule();
  const masked = system.maskSensitiveLogLine(
    "2026-12-27T17:42:11+08:00 sshd: from 203.0.113.5 token=abc123 ip 2001:db8::1"
  );
  assert.match(masked, /2026-12-27T17:42:11\+08:00/);
  assert.match(masked, /\[IP\]/);
  assert.match(masked, /\[IPv6\]/);
  assert.match(masked, /token=\[REDACTED\]/);
  assert.equal(masked.includes("203.0.113.5"), false);
  assert.equal(masked.includes("abc123"), false);
});

test("desktop system UI exposes network, logs, time and service panels", () => {
  const js = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.css"),
    "utf8"
  );
  assert.match(js, /\/node\/system\/network/);
  assert.match(js, /\/node\/system\/networkTest/);
  assert.match(js, /\/node\/system\/logs/);
  assert.match(js, /\/node\/system\/timeSync/);
  assert.match(js, /\/node\/system\/timezone/);
  assert.match(js, /\/node\/system\/services/);
  assert.match(js, /function mountNetwork/);
  assert.match(js, /function mountTime/);
  assert.match(js, /function mountLogs/);
  assert.match(js, /function mountServices/);
  assert.match(js, /data-od-log-action="mask"/);
  assert.match(js, /maskSensitiveLogLine/);
  assert.match(css, /\.od-control-panel/);
  assert.match(css, /\.od-log-row\.is-error/);
  assert.match(css, /\.od-interface-card\.is-up/);
  assert.match(css, /\.od-container-grid/);
});
