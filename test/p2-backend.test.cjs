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

function buildPdf(text) {
  const content = `BT /F1 12 Tf 72 720 Td (${text}) Tj ET`;
  const objects = [
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"],
    [4, `<< /Length ${Buffer.byteLength(content, "latin1")} >>\nstream\n${content}\nendstream`],
    [5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
  ];
  const chunks = [Buffer.from("%PDF-1.7\n%\xE2\xE3\xCF\xD3\n", "latin1")];
  const offsets = [];
  for (const [number, body] of objects) {
    offsets[number] = chunks.reduce((sum, chunk) => sum + chunk.length, 0);
    chunks.push(Buffer.from(`${number} 0 obj\n${body}\nendobj\n`, "latin1"));
  }
  const xrefOffset = chunks.reduce((sum, chunk) => sum + chunk.length, 0);
  const rows = ["0000000000 65535 f "];
  for (let number = 1; number <= 5; number += 1) {
    rows.push(`${String(offsets[number] || 0).padStart(10, "0")} 00000 n `);
  }
  chunks.push(Buffer.from(
    `xref\n0 6\n${rows.join("\n")}\ntrailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n${xrefOffset}\n%%EOF\n`,
    "latin1"
  ));
  return Buffer.concat(chunks);
}

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function buildStoredZip(entries) {
  const localParts = [];
  const centralParts = [];
  let offset = 0;
  for (const entry of entries) {
    const name = Buffer.from(entry.name, "utf8");
    const data = Buffer.from(String(entry.data || ""), "utf8");
    const checksum = crc32(data);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6);
    local.writeUInt32LE(checksum, 14);
    local.writeUInt32LE(data.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(name.length, 26);
    localParts.push(local, name, data);
    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt32LE(checksum, 16);
    central.writeUInt32LE(data.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(name.length, 28);
    central.writeUInt32LE(offset, 42);
    centralParts.push(central, name);
    offset += local.length + name.length + data.length;
  }
  const centralDirectory = Buffer.concat(centralParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralDirectory.length, 12);
  eocd.writeUInt32LE(offset, 16);
  return Buffer.concat([...localParts, centralDirectory, eocd]);
}

function buildDocx(text) {
  return buildStoredZip([
    { name: "[Content_Types].xml", data: "<Types/>" },
    {
      name: "word/document.xml",
      data: `<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>${text}</w:t></w:r></w:p></w:body></w:document>`
    }
  ]);
}

function buildXlsx(text) {
  return buildStoredZip([
    {
      name: "xl/workbook.xml",
      data: `<workbook><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>`
    },
    {
      name: "xl/_rels/workbook.xml.rels",
      data: `<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>`
    },
    {
      name: "xl/worksheets/sheet1.xml",
      data: `<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>${text}</t></is></c></row></sheetData></worksheet>`
    }
  ]);
}

function buildPptx(text) {
  return buildStoredZip([
    {
      name: "ppt/slides/slide1.xml",
      data: `<p:sld><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>${text}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>`
    }
  ]);
}

test("local service exposes P2 system, storage, network, service and preview routes", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-p2-routes-"));
  const commands = [];
  const pdf = buildPdf("OrbitDesk PDF Preview");
  const docx = buildDocx("OrbitDesk Word Preview");
  const xlsx = buildXlsx("OrbitDesk Excel Preview");
  const pptx = buildPptx("OrbitDesk Slide Preview");
  const overviewFixture = [
    "__OD_HOST__",
    "prod-02",
    "__OD_KERNEL__",
    "Linux 6.8.0 x86_64",
    "__OD_ARCH__",
    "x86_64",
    "__OD_CORES__",
    "8",
    "__OD_LOAD__",
    "0.50 0.40 0.30 1/500 1234",
    "__OD_MEM__",
    "MemTotal:       16384000 kB",
    "MemAvailable:    8192000 kB",
    "__OD_SWAP__",
    "Filename\tType\tSize\tUsed\tPriority",
    "/swapfile\tfile\t2097152\t524288\t-2",
    "__OD_CPU__",
    "model name\t: AMD EPYC 7B13",
    "__OD_GPU__",
    "NVIDIA A10, 23028, 1024, 535.104.05"
  ].join("\n");
  const storageFixture = [
    "__OD_DF__",
    "Filesystem     1024-blocks     Used Available Capacity Mounted on",
    "/dev/sda1         102400000 40960000  61440000      40% /",
    "/dev/sdb1         204800000 102400000 102400000     50% /mnt/data",
    "__OD_INODES__",
    "Filesystem       Inodes  IUsed   IFree IUse% Mounted on",
    "/dev/sda1       6400000 640000 5760000   10% /",
    "/dev/sdb1      12800000 128000 12672000    1% /mnt/data",
    "__OD_MOUNTS__",
    "/dev/sda1 / ext4 rw,relatime 0 0",
    "/dev/sdb1 /mnt/data ext4 rw,noatime 0 0",
    "__OD_SWAP__",
    "Filename\tType\tSize\tUsed\tPriority",
    "/swapfile\tfile\t2097152\t524288\t-2",
    "__OD_BACKUPS__",
    "BACKUP_ITEM=fstab-20261227120000-abcdef.bak|2048|1798360000|/etc/fstab|fstab"
  ].join("\n");
  const networkConfigFixture = [
    "__OD_BACKEND__",
    "netplan",
    "__OD_LINKS__",
    "2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc fq_codel state UP\\    link/ether 52:54:00:11:22:33 brd ff:ff:ff:ff:ff:ff",
    "__OD_ADDRS__",
    "2: eth0    inet 10.0.0.8/24 brd 10.0.0.255 scope global eth0",
    "__OD_CONFIGS__",
    "/etc/netplan/90-orbitdesk-eth0.yaml",
    "__OD_BACKUPS__",
    "BACKUP_ITEM=network-netplan-eth0-20261227120000-abcdef.bak|512|1798360100|/etc/netplan/90-orbitdesk-eth0.yaml|netplan"
  ].join("\n");
  const blockDevicesFixture = [
    "__OD_LSBLK__",
    'NAME="sda" TYPE="disk" FSTYPE="" SIZE="500107862016" MOUNTPOINT=""',
    'NAME="vg0-root" TYPE="lvm" FSTYPE="ext4" SIZE="104857600000" MOUNTPOINT="/"',
    'NAME="cryptdata" TYPE="crypt" FSTYPE="xfs" SIZE="209715200000" MOUNTPOINT="/mnt/data"'
  ].join("\n");
  const routingFixture = [
    "__OD_BACKEND__",
    "networkmanager",
    "__OD_VLANS__",
    "5: eth0.10@eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc noqueue state UP mode DEFAULT group default qlen 1000",
    "    vlan protocol 802.1Q id 10 <REORDER_HDR>",
    "__OD_ROUTES__",
    "default via 10.0.0.1 dev eth0 proto dhcp metric 100",
    "10.10.0.0/24 via 10.0.0.2 dev eth0 proto static metric 50"
  ].join("\n");
  const fakeSsh = {
    async runCommand(machine, command, options = {}) {
      commands.push({ command, options });
      let stdout = "";
      if (command === remoteSystem.buildOverviewCommand()) stdout = overviewFixture;
      else if (command === remoteSystem.buildStorageCommand()) stdout = storageFixture;
      else if (command === remoteSystem.buildBlockDevicesCommand()) stdout = blockDevicesFixture;
      else if (command === remoteSystem.buildRoutingCommand()) stdout = routingFixture;
      else if (command === remoteSystem.buildNetworkConfigStatusCommand()) stdout = networkConfigFixture;
      else if (command.includes("__OD_ACTIVE__")) stdout = "__OD_ACTIVE__\nactive\n";
      else if (command.includes("docker logs") && command.includes("bad-container")) {
        return {
          ok: false,
          exitCode: 1,
          stdout: "",
          stderr: "No such container: bad-container",
          timedOut: false,
          durationMs: 5
        };
      }
      else if (command.includes("docker logs")) stdout = "log line 1\nlog line 2\n";
      else if (command === remoteSystem.buildComposeStatusCommand()) {
        stdout = "__OD_COMPOSE__\n" + JSON.stringify([{
          Name: "orbit-stack",
          Status: "running(2)",
          ConfigFiles: "/srv/orbit/docker-compose.yml",
          WorkingDir: "/srv/orbit"
        }]);
      } else if (command.includes("docker compose -p 'bad-project'") ||
          command.includes("docker-compose -p 'bad-project'")) {
        return {
          ok: false,
          exitCode: 1,
          stdout: "",
          stderr: "No such project: bad-project",
          timedOut: false,
          durationMs: 5
        };
      } else if (command.includes("docker compose -p") || command.includes("docker-compose -p")) {
        stdout = "compose action ok";
      } else if (command.includes("docker inspect --format")) {
        stdout = "/api|running|true|2026-12-27T10:00:00Z|0001-01-01T00:00:00Z|2|ghcr.io/example/api:1.2|/app|unless-stopped|172.18.0.5\n";
      }
      else if (command.includes("__OD_BACKEND__=temporary")) {
        stdout = "__OD_BACKEND__=temporary\n";
      }
      else if (command.includes("__OD_BACKEND__=networkmanager")) {
        stdout = "__OD_BACKEND__=networkmanager\n__OD_BACKUP__=/var/lib/orbitdesk/backups/network-networkmanager-route-20261228000000-abcdef.bak\n__OD_NAME__=odv10\n";
      }
      else if (command.includes("__OD_BACKUP__")) stdout = "__OD_BACKUP__=/var/lib/orbitdesk/backups/fstab-20261227120000-abcdef.bak\n";
      else if (command.includes("__OD_ROLLED_BACK__")) stdout = "__OD_ROLLED_BACK__=/etc/fstab\n";
      else if (command.includes("mount -t")) stdout = "mounted";
      else if (command.includes("umount")) stdout = "unmounted";
      else if (command.includes("mkswap")) stdout = "swap created";
      else if (command.includes("swapoff")) stdout = "swap removed";
      else if (command.includes("docker restart")) stdout = "api-1";
      else if (command.includes("docker stop 'bad-container'")) {
        return {
          ok: false,
          exitCode: 1,
          stdout: "",
          stderr: "No such container: bad-container",
          timedOut: false,
          durationMs: 5
        };
      }
      else if (command.includes("docker start") || command.includes("docker stop")) stdout = "ok";
      else if (command === remoteSystem.buildProcessThreadsCommand(101)) {
        stdout = "__OD_THREADS__\nTHREAD=101|Ssl|sshd\nTHREAD=102|S|worker\n";
      } else if (command === remoteSystem.buildProcessConnectionsCommand(101)) {
        stdout = "__OD_CONNECTIONS__\ntcp ESTAB 0 0 10.0.0.2:22 10.0.0.5:54321 users:((\"sshd\",pid=101,fd=3))\n";
      }
      else if (command.includes("netplan apply") || command.includes("networkctl reconfigure") || command.includes("nmcli connection up")) stdout = "applied";
      return {
        ok: true,
        exitCode: 0,
        stdout,
        stderr: "",
        timedOut: false,
        durationMs: 5
      };
    },
    async readRemoteFile(machine, remotePath) {
      if (String(remotePath).endsWith(".pdf")) {
        return {
          ok: true,
          binary: true,
          encoding: "base64",
          bytes: pdf.length,
          content: pdf.toString("base64")
        };
      }
      if (String(remotePath).endsWith(".docx")) {
        return {
          ok: true,
          binary: true,
          encoding: "base64",
          bytes: docx.length,
          content: docx.toString("base64")
        };
      }
      if (String(remotePath).endsWith(".xlsx")) {
        return {
          ok: true,
          binary: true,
          encoding: "base64",
          bytes: xlsx.length,
          content: xlsx.toString("base64")
        };
      }
      if (String(remotePath).endsWith(".pptx")) {
        return {
          ok: true,
          binary: true,
          encoding: "base64",
          bytes: pptx.length,
          content: pptx.toString("base64")
        };
      }
      return {
        ok: true,
        binary: false,
        encoding: "utf8",
        bytes: 5,
        content: "hello"
      };
    },
    async listArchiveEntries(machine, archivePath, format) {
      if (String(archivePath).endsWith(".zip")) {
        return ["docs/", "docs/readme.txt", "bin/app"];
      }
      if (format === "tar.gz") {
        return ["config/", "config/app.yml"];
      }
      return ["notes.txt"];
    },
    async readArchiveEntry(machine, archivePath, format, entry) {
      if (entry.endsWith("readme.txt")) {
        return {
          ok: true,
          archivePath,
          format,
          entry,
          bytes: 18,
          contentBase64: Buffer.from("Archive readme\n\n", "utf8").toString("base64")
        };
      }
      if (entry.endsWith("app")) {
        return {
          ok: true,
          archivePath,
          format,
          entry,
          bytes: 4,
          contentBase64: Buffer.from([0, 1, 2, 255]).toString("base64")
        };
      }
      if (entry.endsWith("report.pdf")) {
        return {
          ok: true,
          archivePath,
          format,
          entry,
          bytes: pdf.length,
          contentBase64: pdf.toString("base64")
        };
      }
      if (entry.endsWith("image.png")) {
        return {
          ok: true,
          archivePath,
          format,
          entry,
          bytes: 4,
          contentBase64: Buffer.from([137, 80, 78, 71]).toString("base64")
        };
      }
      throw new Error("模拟条目超限");
    },
    async moveToTrash() {
      return { ok: true };
    },
    async restoreFromTrash(machine, entry) {
      if (String(entry.name || "").includes("fail")) {
        return { ok: false, error: "restore failed" };
      }
      return { ok: true };
    },
    async purgeTrashEntry(machine, entry) {
      if (String(entry.name || "").includes("fail")) {
        return { ok: false, error: "purge failed" };
      }
      return { ok: true };
    },
    async emptyTrash(machine, entries) {
      return { ok: true, succeededEntryIds: entries.map((entry) => entry.id) };
    }
  };
  const service = createLocalService({ dataDir: dataDirectory, sshBackend: fakeSsh });
  const ports = await service.start(0);
  authToken = ports.accessToken;
  try {
    const added = await request(ports.multiPort, "/node/add", {
      name: "P2 Node",
      ip: "192.0.2.20",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    const id = added.data.id;

    const overview = await request(ports.multiPort, "/node/system/overview", { id });
    assert.equal(overview.code, 200);
    assert.equal(overview.data.host, "prod-02");
    assert.equal(overview.data.load.one, 0.5);
    assert.equal(overview.data.gpu[0].name, "NVIDIA A10");

    const storage = await request(ports.multiPort, "/node/system/storage", { id });
    assert.equal(storage.code, 200);
    assert.equal(storage.data.mounts.length, 2);
    assert.equal(storage.data.backups[0].id, "fstab-20261227120000-abcdef.bak");

    const blockDevices = await request(ports.multiPort, "/node/system/blockDevices", { id });
    assert.equal(blockDevices.data.ok, true);
    assert.equal(blockDevices.data.devices.length, 3);
    assert.equal(blockDevices.data.devices[1].isLvm, true);
    assert.equal(blockDevices.data.devices[2].isEncrypted, true);
    assert.deepEqual(blockDevices.data.counts, { total: 3, lvm: 1, encrypted: 1 });

    const routing = await request(ports.multiPort, "/node/system/routing", { id });
    assert.equal(routing.data.ok, true);
    assert.equal(routing.data.backend, "networkmanager");
    assert.equal(routing.data.vlans[0].name, "eth0.10");
    assert.equal(routing.data.vlans[0].id, 10);
    assert.equal(routing.data.routes.length, 2);
    assert.equal(routing.data.routes[0].via, "10.0.0.1");

    const routeDenied = await request(ports.multiPort, "/node/system/route", {
      id,
      action: "add",
      destination: "10.20.0.0/16",
      gateway: "10.0.0.1",
      device: "eth0",
      persist: false
    });
    assert.equal(routeDenied.code, 400);
    const routeTemporary = await request(ports.multiPort, "/node/system/route", {
      id,
      confirm: true,
      action: "add",
      destination: "10.20.0.0/16",
      gateway: "10.0.0.1",
      device: "eth0",
      persist: false
    });
    assert.equal(routeTemporary.data.ok, true);
    assert.equal(routeTemporary.data.backend, "temporary");
    const routePersistent = await request(ports.multiPort, "/node/system/route", {
      id,
      confirm: true,
      action: "delete",
      destination: "10.20.0.0/16",
      gateway: "10.0.0.1",
      device: "eth0",
      persist: true
    });
    assert.equal(routePersistent.data.ok, true);
    assert.equal(routePersistent.data.backend, "networkmanager");
    assert.match(routePersistent.data.backupId, /^network-networkmanager-route-/);
    const routeBad = await request(ports.multiPort, "/node/system/route", {
      id,
      confirm: true,
      action: "add",
      destination: "10.20.0.0/16;rm -rf /",
      device: "eth0",
      persist: true
    });
    assert.equal(routeBad.code, 400);

    const vlanDenied = await request(ports.multiPort, "/node/system/vlan", {
      id,
      action: "create",
      parent: "eth0",
      vlanId: 10
    });
    assert.equal(vlanDenied.code, 400);
    const vlanCreated = await request(ports.multiPort, "/node/system/vlan", {
      id,
      confirm: true,
      action: "create",
      parent: "eth0",
      vlanId: 10
    });
    assert.equal(vlanCreated.data.ok, true);
    assert.equal(vlanCreated.data.name, "odv10");
    assert.equal(vlanCreated.data.parent, "eth0");
    assert.equal(vlanCreated.data.vlanId, 10);
    assert.equal(vlanCreated.data.backend, "networkmanager");
    const vlanBad = await request(ports.multiPort, "/node/system/vlan", {
      id,
      confirm: true,
      action: "create",
      parent: "eth0;rm",
      vlanId: 10
    });
    assert.equal(vlanBad.code, 400);

    const mountDenied = await request(ports.multiPort, "/node/system/mount", {
      id,
      device: "/dev/sdc1",
      mountpoint: "/mnt/backup",
      fstype: "ext4"
    });
    assert.equal(mountDenied.code, 400);
    const mounted = await request(ports.multiPort, "/node/system/mount", {
      id,
      confirm: true,
      device: "/dev/sdc1",
      mountpoint: "/mnt/backup",
      fstype: "ext4",
      options: "defaults,noatime",
      persist: true
    });
    assert.equal(mounted.data.ok, true);
    assert.equal(mounted.data.mounted, true);
    assert.match(mounted.data.backupId, /^fstab-/);
    const unmounted = await request(ports.multiPort, "/node/system/unmount", {
      id,
      confirm: true,
      mountpoint: "/mnt/backup"
    });
    assert.equal(unmounted.data.unmounted, true);

    const swapCreate = await request(ports.multiPort, "/node/system/swap/create", {
      id,
      confirm: true,
      path: "/swapfile",
      sizeMb: 512
    });
    assert.equal(swapCreate.data.created, true);
    const swapRemove = await request(ports.multiPort, "/node/system/swap/remove", {
      id,
      confirm: true,
      path: "/swapfile"
    });
    assert.equal(swapRemove.data.removed, true);
    const rollback = await request(ports.multiPort, "/node/system/storage/rollback", {
      id,
      confirm: true,
      backupId: "fstab-20261227120000-abcdef.bak"
    });
    assert.equal(rollback.data.rolledBack, true);

    const serviceDenied = await request(ports.multiPort, "/node/system/serviceAction", {
      id,
      unit: "nginx.service",
      action: "restart"
    });
    assert.equal(serviceDenied.code, 400);
    const serviceAction = await request(ports.multiPort, "/node/system/serviceAction", {
      id,
      confirm: true,
      unit: "nginx.service",
      action: "restart"
    });
    assert.equal(serviceAction.data.ok, true);
    assert.equal(serviceAction.data.active, "active");

    const containerAction = await request(ports.multiPort, "/node/system/containerAction", {
      id,
      confirm: true,
      containerId: "api-1",
      action: "restart"
    });
    assert.equal(containerAction.data.ok, true);
    const containerBatchDenied = await request(ports.multiPort, "/node/system/containerBatch", {
      id,
      containerIds: ["api-1"],
      action: "stop"
    });
    assert.equal(containerBatchDenied.code, 400);
    const containerBatchInvalid = await request(ports.multiPort, "/node/system/containerBatch", {
      id,
      confirm: true,
      containerIds: ["api-1", "bad;id"],
      action: "stop"
    });
    assert.equal(containerBatchInvalid.code, 400);
    const containerBatch = await request(ports.multiPort, "/node/system/containerBatch", {
      id,
      confirm: true,
      containerIds: ["api-1", "bad-container"],
      action: "stop"
    });
    assert.equal(containerBatch.data.ok, false);
    assert.equal(containerBatch.data.total, 2);
    assert.equal(containerBatch.data.succeeded, 1);
    assert.equal(containerBatch.data.failed, 1);
    assert.equal(containerBatch.data.results[1].containerId, "bad-container");
    assert.match(containerBatch.data.results[1].error, /No such container/);
    const containerLogs = await request(ports.multiPort, "/node/system/containerLogs", {
      id,
      containerId: "api-1",
      tail: 100
    });
    assert.equal(containerLogs.data.logs, "log line 1\nlog line 2\n");
    const containerLogsBatchInvalid = await request(ports.multiPort, "/node/system/containerLogsBatch", {
      id,
      containerIds: ["api-1", "bad;id"]
    });
    assert.equal(containerLogsBatchInvalid.code, 400);
    const containerLogsBatchTooMany = await request(ports.multiPort, "/node/system/containerLogsBatch", {
      id,
      containerIds: Array.from({ length: 21 }, (_, index) => `c${index}`)
    });
    assert.equal(containerLogsBatchTooMany.code, 400);
    const containerLogsBatchBadTail = await request(ports.multiPort, "/node/system/containerLogsBatch", {
      id,
      containerIds: ["api-1"],
      tail: 1001
    });
    assert.equal(containerLogsBatchBadTail.code, 400);
    const containerLogsBatch = await request(ports.multiPort, "/node/system/containerLogsBatch", {
      id,
      containerIds: ["api-1", "bad-container"],
      tail: 100
    });
    assert.equal(containerLogsBatch.data.ok, false);
    assert.equal(containerLogsBatch.data.total, 2);
    assert.equal(containerLogsBatch.data.succeeded, 1);
    assert.equal(containerLogsBatch.data.failed, 1);
    assert.equal(containerLogsBatch.data.results[0].logs, "log line 1\nlog line 2\n");
    assert.equal(containerLogsBatch.data.results[1].ok, false);
    assert.match(containerLogsBatch.data.results[1].error, /No such container/);
    const compose = await request(ports.multiPort, "/node/system/compose", { id });
    assert.equal(compose.data.available, true);
    assert.equal(compose.data.projects[0].name, "orbit-stack");
    const composeDenied = await request(ports.multiPort, "/node/system/composeAction", {
      id,
      project: "orbit-stack",
      configFiles: ["/srv/orbit/docker-compose.yml"],
      action: "restart"
    });
    assert.equal(composeDenied.code, 400);
    const composeAction = await request(ports.multiPort, "/node/system/composeAction", {
      id,
      confirm: true,
      project: "orbit-stack",
      configFiles: ["/srv/orbit/docker-compose.yml"],
      action: "restart"
    });
    assert.equal(composeAction.data.ok, true);
    assert.equal(composeAction.data.project, "orbit-stack");
    assert.equal(composeAction.data.action, "restart");
    const composeBatchDenied = await request(ports.multiPort, "/node/system/composeBatch", {
      id,
      projects: [{
        project: "orbit-stack",
        configFiles: ["/srv/orbit/docker-compose.yml"]
      }],
      action: "restart"
    });
    assert.equal(composeBatchDenied.code, 400);
    const composeBatchDuplicate = await request(ports.multiPort, "/node/system/composeBatch", {
      id,
      confirm: true,
      projects: [
        { project: "orbit-stack", configFiles: ["/srv/orbit/docker-compose.yml"] },
        { project: "orbit-stack", configFiles: ["/srv/orbit/docker-compose.yml"] }
      ],
      action: "restart"
    });
    assert.equal(composeBatchDuplicate.code, 400);
    const composeBatchBadAction = await request(ports.multiPort, "/node/system/composeBatch", {
      id,
      confirm: true,
      projects: [{
        project: "orbit-stack",
        configFiles: ["/srv/orbit/docker-compose.yml"]
      }],
      action: "down"
    });
    assert.equal(composeBatchBadAction.code, 400);
    const composeBatch = await request(ports.multiPort, "/node/system/composeBatch", {
      id,
      confirm: true,
      projects: [
        { project: "orbit-stack", configFiles: ["/srv/orbit/docker-compose.yml"] },
        { project: "bad-project", configFiles: ["/srv/orbit/docker-compose.yml"] }
      ],
      action: "restart"
    });
    assert.equal(composeBatch.data.ok, false);
    assert.equal(composeBatch.data.total, 2);
    assert.equal(composeBatch.data.succeeded, 1);
    assert.equal(composeBatch.data.failed, 1);
    assert.equal(composeBatch.data.results[1].project, "bad-project");
    assert.match(composeBatch.data.results[1].error, /No such project/);
    const inspect = await request(ports.multiPort, "/node/system/containerInspect", {
      id,
      containerId: "abc123"
    });
    assert.equal(inspect.data.ok, true);
    assert.equal(inspect.data.name, "api");
    assert.equal(inspect.data.restartCount, 2);
    const threads = await request(ports.multiPort, "/node/process/threads", {
      id,
      pid: 101
    });
    assert.equal(threads.data.ok, true);
    assert.equal(threads.data.threads.length, 2);
    assert.equal(threads.data.threads[1].command, "worker");
    const connections = await request(ports.multiPort, "/node/process/connections", {
      id,
      pid: 101
    });
    assert.equal(connections.data.ok, true);
    assert.equal(connections.data.connections[0].remote, "10.0.0.5:54321");
    const badThreadPid = await request(ports.multiPort, "/node/process/threads", {
      id,
      pid: 1
    });
    assert.equal(badThreadPid.code, 400);

    const networkConfig = await request(ports.multiPort, "/node/system/networkConfig", { id });
    assert.equal(networkConfig.data.backend, "netplan");
    assert.equal(networkConfig.data.writable, true);
    const networkApplyDenied = await request(ports.multiPort, "/node/system/networkConfig/apply", {
      id,
      backend: "netplan",
      interface: "eth0",
      mode: "dhcp"
    });
    assert.equal(networkApplyDenied.code, 400);
    const networkApply = await request(ports.multiPort, "/node/system/networkConfig/apply", {
      id,
      confirm: true,
      backend: "netplan",
      interface: "eth0",
      mode: "static",
      address: "10.0.0.10",
      prefix: 24,
      gateway: "10.0.0.1",
      dns: ["1.1.1.1", "8.8.8.8"]
    });
    assert.equal(networkApply.data.applied, true);
    assert.equal(networkApply.data.interface, "eth0");
    const networkRollback = await request(ports.multiPort, "/node/system/networkConfig/rollback", {
      id,
      confirm: true,
      backupId: "network-netplan-eth0-20261227120000-abcdef.bak"
    });
    assert.equal(networkRollback.data.rolledBack, true);

    const pdfPreview = await request(ports.multiPort, "/node/files/preview", {
      id,
      path: "/tmp/report.pdf"
    });
    assert.equal(pdfPreview.data.ok, true);
    assert.equal(pdfPreview.data.kind, "pdf");
    assert.equal(pdfPreview.data.pageCount, 1);
    assert.match(pdfPreview.data.text, /OrbitDesk PDF Preview/);
    const pdfTextInline = await request(ports.multiPort, "/node/files/pdfText", {
      path: "/tmp/report.pdf",
      contentBase64: pdf.toString("base64")
    });
    assert.equal(pdfTextInline.data.ok, true);
    assert.equal(pdfTextInline.data.kind, "pdf");
    assert.equal(pdfTextInline.data.pageCount, 1);
    assert.match(pdfTextInline.data.text, /OrbitDesk PDF Preview/);
    const pdfTextInvalid = await request(ports.multiPort, "/node/files/pdfText", {
      path: "/tmp/report.pdf",
      contentBase64: "not-base64!"
    });
    assert.equal(pdfTextInvalid.code, 400);
    assert.equal(pdfTextInvalid.data, null);

    const docxPreview = await request(ports.multiPort, "/node/files/preview", {
      id,
      path: "/tmp/report.docx"
    });
    assert.equal(docxPreview.data.ok, true);
    assert.equal(docxPreview.data.kind, "docx");
    assert.match(docxPreview.data.text, /OrbitDesk Word Preview/);
    assert.equal(docxPreview.data.layout.ok, true);
    assert.equal(docxPreview.data.layout.kind, "docx");
    assert.equal(docxPreview.data.layout.sections.length, 1);
    assert.match(docxPreview.data.layout.sections[0].html, /OrbitDesk Word Preview/);
    const xlsxPreview = await request(ports.multiPort, "/node/files/preview", {
      id,
      path: "/tmp/sales.xlsx"
    });
    assert.equal(xlsxPreview.data.ok, true);
    assert.equal(xlsxPreview.data.kind, "xlsx");
    assert.match(xlsxPreview.data.text, /OrbitDesk Excel Preview/);
    assert.equal(xlsxPreview.data.sheetNames[0], "Sheet1");
    assert.equal(xlsxPreview.data.layout.ok, true);
    assert.equal(xlsxPreview.data.layout.sections[0].title, "Sheet1");
    assert.match(xlsxPreview.data.layout.sections[0].html, /od-sheet-table/);
    const pptxPreview = await request(ports.multiPort, "/node/files/preview", {
      id,
      path: "/tmp/deck.pptx"
    });
    assert.equal(pptxPreview.data.ok, true);
    assert.equal(pptxPreview.data.kind, "pptx");
    assert.match(pptxPreview.data.text, /OrbitDesk Slide Preview/);
    assert.equal(pptxPreview.data.layout.ok, true);
    assert.equal(pptxPreview.data.layout.sections[0].type, "slide");
    assert.match(pptxPreview.data.layout.sections[0].html, /OrbitDesk Slide Preview/);

    const archiveList = await request(ports.multiPort, "/node/files/archiveList", {
      id,
      path: "/tmp/bundle.zip"
    });
    assert.equal(archiveList.data.ok, true);
    assert.equal(archiveList.data.format, "zip");
    assert.equal(archiveList.data.count, 3);
    assert.deepEqual(archiveList.data.entries, ["docs/", "docs/readme.txt", "bin/app"]);
    const badArchive = await request(ports.multiPort, "/node/files/archiveList", {
      id,
      path: "/tmp/notes.txt"
    });
    assert.equal(badArchive.code, 400);
    const archiveText = await request(ports.multiPort, "/node/files/archiveEntry", {
      id,
      path: "/tmp/bundle.zip",
      entry: "docs/readme.txt"
    });
    assert.equal(archiveText.data.ok, true);
    assert.equal(archiveText.data.kind, "text");
    assert.equal(archiveText.data.name, "readme.txt");
    assert.match(archiveText.data.content, /Archive readme/);
    const archiveBinary = await request(ports.multiPort, "/node/files/archiveEntry", {
      id,
      path: "/tmp/bundle.zip",
      entry: "bin/app"
    });
    assert.equal(archiveBinary.data.kind, "binary");
    assert.equal(archiveBinary.data.binary, true);
    assert.equal(archiveBinary.data.encoding, "base64");
    assert.deepEqual(
      Buffer.from(archiveBinary.data.content, "base64"),
      Buffer.from([0, 1, 2, 255])
    );
    const archivePdf = await request(ports.multiPort, "/node/files/archiveEntry", {
      id,
      path: "/tmp/bundle.zip",
      entry: "docs/report.pdf"
    });
    assert.equal(archivePdf.data.kind, "pdf");
    assert.match(archivePdf.data.text, /OrbitDesk PDF Preview/);
    const archiveImage = await request(ports.multiPort, "/node/files/archiveEntry", {
      id,
      path: "/tmp/bundle.zip",
      entry: "docs/image.png"
    });
    assert.equal(archiveImage.data.kind, "image");
    assert.equal(archiveImage.data.mime, "image/png");
    const archiveBadEntry = await request(ports.multiPort, "/node/files/archiveEntry", {
      id,
      path: "/tmp/bundle.zip",
      entry: "large.bin"
    });
    assert.equal(archiveBadEntry.data.ok, false);
    assert.match(archiveBadEntry.data.error, /模拟条目超限/);
    const archiveMissingEntry = await request(ports.multiPort, "/node/files/archiveEntry", {
      id,
      path: "/tmp/bundle.zip"
    });
    assert.equal(archiveMissingEntry.code, 400);
    const archiveBadPath = await request(ports.multiPort, "/node/files/archiveEntry", {
      id,
      path: "/tmp/notes.txt",
      entry: "readme.txt"
    });
    assert.equal(archiveBadPath.code, 400);

    const trashEntries = [];
    for (const name of ["keep.txt", "fail.txt", "old.txt"]) {
      const moved = await request(ports.multiPort, "/node/files/trash", {
        id,
        path: `/home/root/${name}`,
        type: "file",
        size: 10
      });
      assert.equal(moved.data.ok, true);
      trashEntries.push(moved.data.entry);
    }
    const filtered = await request(ports.multiPort, "/node/files/trash/list", {
      id,
      query: "fail",
      kind: "file"
    });
    assert.equal(filtered.data.list.length, 1);
    assert.equal(filtered.data.allTotal, 3);
    const batchRestore = await request(ports.multiPort, "/node/files/trash/restoreBatch", {
      id,
      entryIds: [trashEntries[0].id, trashEntries[1].id]
    });
    assert.equal(batchRestore.data.restored, 1);
    assert.equal(batchRestore.data.failed, 1);
    assert.equal(batchRestore.data.ok, false);
    const batchPurge = await request(ports.multiPort, "/node/files/trash/purgeBatch", {
      id,
      entryIds: [trashEntries[1].id, trashEntries[2].id]
    });
    assert.equal(batchPurge.data.removed, 1);
    assert.equal(batchPurge.data.failed, 1);
    const cleanupDenied = await request(ports.multiPort, "/node/files/trash/cleanup", {
      id,
      olderThanDays: 30
    });
    assert.equal(cleanupDenied.code, 400);
    const cleanup = await request(ports.multiPort, "/node/files/trash/cleanup", {
      id,
      olderThanDays: 30,
      confirm: true
    });
    assert.equal(cleanup.data.ok, true);
    assert.equal(cleanup.data.removed, 0);

    const policyDefault = await request(ports.multiPort, "/node/files/trash/policy", { id });
    assert.equal(policyDefault.data.policy.maxItems, 200);
    assert.equal(policyDefault.data.policy.retentionDays, 30);
    assert.equal(policyDefault.data.policy.autoTrim, true);
    const badPolicy = await request(ports.multiPort, "/node/files/trash/policy/save", {
      maxItems: 5,
      retentionDays: 30,
      autoTrim: true
    });
    assert.equal(badPolicy.code, 400);
    const savedPolicy = await request(ports.multiPort, "/node/files/trash/policy/save", {
      maxItems: 10,
      retentionDays: 7,
      autoTrim: true
    });
    assert.equal(savedPolicy.data.ok, true);
    assert.equal(savedPolicy.data.policy.maxItems, 10);
    let lastMoved = null;
    for (let index = 0; index < 10; index += 1) {
      lastMoved = await request(ports.multiPort, "/node/files/trash", {
        id,
        path: `/home/root/policy-${index}.txt`,
        type: "file",
        size: 1
      });
    }
    assert.equal(lastMoved.data.autoRemoved, 1);
    const afterAutoTrim = await request(ports.multiPort, "/node/files/trash/list", { id });
    assert.equal(afterAutoTrim.data.allTotal <= 10, true);
    const trimDenied = await request(ports.multiPort, "/node/files/trash/trim", {
      id,
      maxItems: 10
    });
    assert.equal(trimDenied.code, 400);
    const trimmed = await request(ports.multiPort, "/node/files/trash/trim", {
      id,
      maxItems: 10,
      confirm: true
    });
    assert.equal(trimmed.data.ok, true);
  } finally {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});
