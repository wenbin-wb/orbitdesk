const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");
const remoteSystem = require("../src/remote-system.cjs");

let authToken = "";

async function request(port, route, body = {}) {
  const response = await fetch(`http://127.0.0.1:${port}${route}`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(authToken ? { "X-Orbit-Token": authToken } : {})
    },
    body: JSON.stringify(body)
  });
  return response.json();
}

test("local service exposes system center endpoints with validation and real parsing", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-system-routes-"));
  const commands = [];
  const networkFixture = [
    "__OD_HOST__",
    "prod-01",
    "__OD_KERNEL__",
    "Linux 6.8 x86_64",
    "__OD_LINKS__",
    "2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc fq_codel state UP\\    link/ether 52:54:00:11:22:33 brd ff:ff:ff:ff:ff:ff",
    "__OD_ADDRS__",
    "2: eth0    inet 10.0.0.8/24 brd 10.0.0.255 scope global eth0",
    "__OD_ROUTES__",
    "default via 10.0.0.1 dev eth0",
    "__OD_DNS__",
    "nameserver 1.1.1.1",
    "__OD_LISTEN__",
    'tcp LISTEN 0 4096 0.0.0.0:22 0.0.0.0:* users:(("sshd",pid=10,fd=3))'
  ].join("\n");
  const fakeSsh = {
    async runCommand(machine, command, options = {}) {
      commands.push({ command, options });
      let stdout = "";
      if (command === remoteSystem.buildNetworkInfoCommand()) {
        stdout = networkFixture;
      } else if (command.includes("__OD_TEST_HOST__")) {
        stdout = "__OD_TEST_HOST__\nexample.com\n__OD_TEST_DNS__\n93.184.216.34 STREAM\n__OD_TEST_PING__\nok\n__OD_TEST_TCP__\nok\n";
      } else if (command.includes("__OD_LAST__")) {
        stdout = "__OD_LAST__\nroot pts/0 Sun Dec 27 10:00\n__OD_AUTH__\nsshd: Accepted publickey\n";
      } else if (command.includes("journalctl") && !command.includes("__OD_")) {
        stdout = "2026-12-27T10:00:00+08:00 prod sshd: Accepted publickey\n";
      } else if (command.includes("__OD_EPOCH__")) {
        stdout = [
          "__OD_EPOCH__",
          "1798360000",
          "__OD_LOCAL__",
          "2026-12-27 17:46:40 +0800 CST",
          "__OD_UTC__",
          "2026-12-27 09:46:40 UTC",
          "__OD_TIMEZONE__",
          "Asia/Shanghai",
          "__OD_NTP_SYNC__",
          "yes",
          "__OD_NTP_ENABLED__",
          "yes",
          "__OD_NTP_DAEMONS__",
          "chronyd"
        ].join("\n");
      } else if (command.includes("__OD_SYSTEMD__")) {
        stdout = [
          "__OD_SYSTEMD__",
          "available",
          "__OD_FAILED__",
          "__OD_RUNNING__",
          "sshd.service loaded active running OpenSSH server",
          "__OD_DOCKER__",
          "__OD_NO_DOCKER__"
        ].join("\n");
      } else if (command.includes("ps -p 101")) {
        stdout = "101 1 root Ssl 10:00 1.2 0.8 4096 8192 Sun Dec 27 09:00:00 2026 /usr/sbin/sshd -D\n\n__OD_DONE__\n";
      } else if (command.includes("set-ntp true") || command.includes("set-timezone")) {
        stdout = "applied";
      }
      return {
        ok: true,
        exitCode: 0,
        stdout,
        stderr: "",
        timedOut: false,
        durationMs: 7
      };
    }
  };
  const service = createLocalService({ dataDir: dataDirectory, sshBackend: fakeSsh });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const added = await request(ports.multiPort, "/node/add", {
      name: "System Node",
      ip: "192.0.2.9",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    const id = added.data.id;
    const network = await request(ports.multiPort, "/node/system/network", { id });
    assert.equal(network.code, 200);
    assert.equal(network.data.host, "prod-01");
    assert.equal(network.data.interfaces[0].name, "eth0");
    assert.equal(network.data.listeners[0].port, 22);

    const tested = await request(ports.multiPort, "/node/system/networkTest", {
      id,
      host: "example.com",
      port: 443
    });
    assert.equal(tested.code, 200);
    assert.equal(tested.data.reachable, true);
    assert.equal(tested.data.tcp, true);

    const systemLogs = await request(ports.multiPort, "/node/system/logs", {
      id,
      scope: "system"
    });
    assert.equal(systemLogs.code, 200);
    assert.match(systemLogs.data.lines[0], /sshd/);
    const loginLogs = await request(ports.multiPort, "/node/system/logs", {
      id,
      scope: "login"
    });
    assert.equal(loginLogs.data.sections.length, 2);

    const time = await request(ports.multiPort, "/node/system/time", { id });
    assert.equal(time.data.timezone, "Asia/Shanghai");
    assert.equal(time.data.ntpSynchronized, true);

    const sync = await request(ports.multiPort, "/node/system/timeSync", { id });
    assert.equal(sync.code, 400);
    const confirmedSync = await request(ports.multiPort, "/node/system/timeSync", {
      id,
      confirm: true
    });
    assert.equal(confirmedSync.code, 200);
    assert.equal(confirmedSync.data.ok, true);
    assert.equal(commands.some((entry) => entry.command.includes("set-ntp true")), true);

    const invalidZone = await request(ports.multiPort, "/node/system/timezone", {
      id,
      timezone: "../../etc/passwd",
      confirm: true
    });
    assert.equal(invalidZone.code, 400);
    const timezone = await request(ports.multiPort, "/node/system/timezone", {
      id,
      timezone: "Asia/Tokyo",
      confirm: true
    });
    assert.equal(timezone.data.ok, true);
    assert.equal(timezone.data.timezone, "Asia/Tokyo");

    const services = await request(ports.multiPort, "/node/system/services", { id });
    assert.equal(services.data.systemdAvailable, true);
    assert.equal(services.data.running[0].unit, "sshd.service");
    assert.equal(services.data.docker.available, false);

    const process = await request(ports.multiPort, "/node/process/info", { id, pid: 101 });
    assert.equal(process.data.ok, true);
    assert.equal(process.data.user, "root");
    assert.equal(process.data.rssBytes, 4096 * 1024);
    const badProcess = await request(ports.multiPort, "/node/process/info", { id, pid: 1 });
    assert.equal(badProcess.code, 400);
    const badTarget = await request(ports.multiPort, "/node/system/networkTest", {
      id,
      host: "bad host; rm -rf /"
    });
    assert.equal(badTarget.code, 400);
  } finally {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});
