const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const test = require("node:test");
const {
  validateNetworkTarget,
  normalizeTimezone,
  buildNetworkInfoCommand,
  parseNetworkInfo,
  buildNetworkTestCommand,
  parseNetworkTest,
  buildLogsCommand,
  parseLogs,
  buildTimeStatusCommand,
  parseTimeStatus,
  buildTimeSyncCommand,
  buildTimezoneCommand,
  buildServicesCommand,
  parseServices,
  normalizeProcessPid,
  buildProcessInfoCommand,
  parseProcessInfo,
  buildProcessThreadsCommand,
  parseProcessThreads,
  buildProcessConnectionsCommand,
  parseProcessConnections,
  buildOverviewCommand,
  parseOverview,
  buildStorageCommand,
  parseStorage,
  buildBlockDevicesCommand,
  parseBlockDevices,
  buildRoutingCommand,
  parseRoutingInfo,
  buildMountCommand,
  buildUnmountCommand,
  buildSwapCreateCommand,
  buildSwapRemoveCommand,
  buildRollbackCommand,
  buildServiceActionCommand,
  parseServiceAction,
  buildContainerActionCommand,
  normalizeContainerBatchIds,
  buildContainerLogsCommand,
  parseContainerLogs,
  buildComposeStatusCommand,
  parseComposeStatus,
  normalizeComposeProject,
  normalizeComposeConfigFiles,
  normalizeComposeAction,
  normalizeComposeBatchAction,
  normalizeComposeBatchItems,
  buildComposeActionCommand,
  buildContainerInspectCommand,
  parseContainerInspect,
  buildNetworkConfigStatusCommand,
  parseNetworkConfigStatus,
  buildNetworkConfigApplyCommand,
  buildNetworkConfigRollbackCommand
} = require("../src/remote-system.cjs");

function assertShellSyntax(command) {
  const result = spawnSync("/bin/sh", ["-n"], {
    input: command,
    encoding: "utf8"
  });
  assert.equal(
    result.status,
    0,
    `shell syntax check failed: ${result.stderr}`
  );
}

test("network targets and timezone names reject unsafe input", () => {
  assert.deepEqual(validateNetworkTarget({ host: "Example.COM.", port: "443" }), {
    host: "example.com",
    port: 443
  });
  assert.deepEqual(validateNetworkTarget({ host: "2001:db8::1" }), {
    host: "2001:db8::1",
    port: null
  });
  assert.throws(() => validateNetworkTarget({ host: "example.com; rm -rf /" }));
  assert.throws(() => validateNetworkTarget({ host: "localhost", port: 70000 }));
  assert.equal(normalizeTimezone("Asia/Shanghai"), "Asia/Shanghai");
  assert.equal(normalizeTimezone("UTC"), "UTC");
  assert.throws(() => normalizeTimezone("../../etc/passwd"));
  assert.throws(() => normalizeTimezone("Mars/Olympus_Mons"));
});

test("network info parser normalizes Linux interfaces, DNS, routes and listeners", () => {
  const fixture = [
    "__OD_HOST__",
    "prod-node-01",
    "__OD_KERNEL__",
    "Linux 6.8.0 x86_64",
    "__OD_LINKS__",
    "1: lo: <LOOPBACK,UP,LOWER_UP> mtu 65536 qdisc noqueue state UNKNOWN mode DEFAULT group default qlen 1000\\    link/loopback 00:00:00:00:00:00 brd 00:00:00:00:00:00",
    "2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc fq_codel state UP mode DEFAULT group default qlen 1000\\    link/ether 52:54:00:ab:cd:ef brd ff:ff:ff:ff:ff:ff",
    "__OD_ADDRS__",
    "1: lo    inet 127.0.0.1/8 scope host lo",
    "2: eth0    inet 10.20.30.40/24 brd 10.20.30.255 scope global eth0",
    "2: eth0    inet6 2001:db8::10/64 scope global dynamic mngtmpaddr",
    "__OD_ROUTES__",
    "default via 10.20.30.1 dev eth0 proto static",
    "10.20.30.0/24 dev eth0 proto kernel scope link src 10.20.30.40",
    "__OD_DNS__",
    "nameserver 1.1.1.1",
    "nameserver 8.8.8.8",
    "search corp.example.com lab.example.com",
    "options ndots:2 timeout:2",
    "__OD_LISTEN__",
    'tcp LISTEN 0 4096 0.0.0.0:22 0.0.0.0:* users:(("sshd",pid=701,fd=3))',
    'tcp LISTEN 0 511 127.0.0.1:3000 0.0.0.0:* users:(("node",pid=910,fd=22))',
    'udp UNCONN 0 0 127.0.0.53%lo:53 0.0.0.0:* users:(("systemd-resolve",pid=301,fd=12))'
  ].join("\n");
  const info = parseNetworkInfo(fixture);
  assert.equal(info.host, "prod-node-01");
  assert.equal(info.kernel, "Linux 6.8.0 x86_64");
  const eth0 = info.interfaces.find((item) => item.name === "eth0");
  assert.ok(eth0);
  assert.equal(eth0.state, "up");
  assert.equal(eth0.mtu, 1500);
  assert.equal(eth0.mac, "52:54:00:ab:cd:ef");
  assert.deepEqual(
    eth0.addresses.map((item) => item.cidr),
    ["10.20.30.40/24", "2001:db8::10/64"]
  );
  assert.deepEqual(info.dns, {
    servers: ["1.1.1.1", "8.8.8.8"],
    search: ["corp.example.com", "lab.example.com"],
    options: ["ndots:2", "timeout:2"]
  });
  assert.deepEqual(info.defaultGateways, [
    { gateway: "10.20.30.1", interface: "eth0" }
  ]);
  assert.equal(info.listeners.length, 3);
  assert.deepEqual(
    info.listeners.map((item) => [item.protocol, item.port, item.process]),
    [
      ["tcp", 22, "sshd"],
      ["udp", 53, "systemd-resolve"],
      ["tcp", 3000, "node"]
    ]
  );
});

test("network info parser supports macOS ifconfig output", () => {
  const fixture = [
    "__OD_HOST__",
    "mac-dev",
    "__OD_LINKS__",
    "en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500",
    "\tether f0:18:98:aa:bb:cc",
    "\tinet 192.168.50.12 netmask 0xffffff00 broadcast 192.168.50.255",
    "\tinet6 fe80::1%en0 prefixlen 64 secured scopeid 0x4",
    "\tstatus: active",
    "__OD_ROUTES__",
    "Routing tables",
    "Internet:",
    "Destination Gateway Flags Netif Expire",
    "default 192.168.50.1 UGScg en0",
    "__OD_DNS__",
    "nameserver 192.168.50.1",
    "__OD_LISTEN__",
    "tcp4 0 0 127.0.0.1.631 *.* LISTEN"
  ].join("\n");
  const info = parseNetworkInfo(fixture);
  const en0 = info.interfaces.find((item) => item.name === "en0");
  assert.ok(en0);
  assert.equal(en0.mac, "f0:18:98:aa:bb:cc");
  assert.equal(en0.mtu, 1500);
  assert.equal(en0.state, "active");
  assert.equal(en0.addresses[0].cidr, "192.168.50.12/24");
  assert.equal(en0.addresses[1].cidr, "fe80::1/64");
  assert.deepEqual(info.defaultGateways, [
    { gateway: "192.168.50.1", interface: "en0" }
  ]);
  assert.equal(info.listeners[0].port, 631);
});

test("network diagnostics build valid shell and parse DNS, ping and TCP checks", () => {
  const built = buildNetworkTestCommand({ host: "example.com", port: 443 });
  assert.equal(built.host, "example.com");
  assert.equal(built.port, 443);
  assertShellSyntax(built.command);
  const result = parseNetworkTest([
    "__OD_TEST_HOST__",
    "example.com",
    "__OD_TEST_DNS__",
    "93.184.216.34 STREAM example.com",
    "__OD_TEST_PING__",
    "ok",
    "__OD_TEST_TCP__",
    "ok"
  ].join("\n"), { host: "example.com", port: 443 });
  assert.equal(result.reachable, true);
  assert.equal(result.ping, true);
  assert.equal(result.tcp, true);
  assert.deepEqual(result.dns, ["93.184.216.34 STREAM example.com"]);
});

test("log commands cover system and login scopes with bounded structured parsing", () => {
  assertShellSyntax(buildLogsCommand("system"));
  assertShellSyntax(buildLogsCommand("login"));
  const login = parseLogs([
    "__OD_LAST__",
    "root pts/0 10.0.0.5 Sun Dec 27 10:00 still logged in",
    "__OD_AUTH__",
    "2026-12-27T10:00:01+0800 host sshd[123]: Accepted publickey for root"
  ].join("\n"), "login");
  assert.equal(login.scope, "login");
  assert.equal(login.sections.length, 2);
  assert.equal(login.lines.length, 2);
  const system = parseLogs("line one\n\nline two  \n", "system");
  assert.deepEqual(system.lines, ["line one", "line two"]);
});

test("time status, timezone and NTP commands are parsed and safely bounded", () => {
  const statusFixture = [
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
  const status = parseTimeStatus(statusFixture);
  assert.equal(status.epoch, 1798360000);
  assert.equal(status.timezone, "Asia/Shanghai");
  assert.equal(status.ntpEnabled, true);
  assert.equal(status.ntpSynchronized, true);
  assert.deepEqual(status.ntpDaemons, ["chronyd"]);
  assertShellSyntax(buildTimeStatusCommand());
  assertShellSyntax(buildTimeSyncCommand());
  assertShellSyntax(buildTimezoneCommand("America/New_York"));
  assert.match(buildTimezoneCommand("Asia/Tokyo"), /set-timezone 'Asia\/Tokyo'/);
});

test("service overview parses failed units, running services and Docker containers", () => {
  const command = buildServicesCommand();
  assertShellSyntax(command);
  const overview = parseServices([
    "__OD_SYSTEMD__",
    "available",
    "__OD_FAILED__",
    "● nginx.service loaded failed failed A high performance web server",
    "__OD_RUNNING__",
    "sshd.service loaded active running OpenBSD Secure Shell server",
    "docker.service loaded active running Docker Application Container Engine",
    "__OD_DOCKER__",
    "abc123\tapi\tghcr.io/example/api:1.2\trunning\t0.0.0.0:8080->8080/tcp"
  ].join("\n"));
  assert.equal(overview.systemdAvailable, true);
  assert.equal(overview.failed.length, 1);
  assert.equal(overview.failed[0].unit, "nginx.service");
  assert.equal(overview.running.length, 2);
  assert.equal(overview.docker.available, true);
  assert.deepEqual(overview.docker.containers[0], {
    id: "abc123",
    name: "api",
    image: "ghcr.io/example/api:1.2",
    status: "running",
    ports: "0.0.0.0:8080->8080/tcp"
  });
  const unavailable = parseServices("__OD_DOCKER__\n__OD_NO_DOCKER__\n");
  assert.equal(unavailable.docker.available, false);
});

test("process detail command parses identity, resource and start-time properties", () => {
  assert.equal(normalizeProcessPid("101"), 101);
  assert.throws(() => normalizeProcessPid("1"));
  assert.throws(() => normalizeProcessPid("bad"));
  assertShellSyntax(buildProcessInfoCommand(101));
  const detail = parseProcessInfo([
    "101 1 root Ssl 2-04:05:06 12.5 3.4 184320 998400 Sun Dec 27 09:10:11 2026 /usr/bin/nginx -g daemon off;",
    "",
    "__OD_DONE__"
  ].join("\n"));
  assert.equal(detail.ok, true);
  assert.equal(detail.pid, 101);
  assert.equal(detail.user, "root");
  assert.equal(detail.state, "Ssl");
  assert.equal(detail.elapsed, "2-04:05:06");
  assert.equal(detail.rssBytes, 184320 * 1024);
  assert.equal(detail.startedAt, "Sun Dec 27 09:10:11 2026");
  assert.equal(detail.command, "/usr/bin/nginx -g daemon off;");
  assert.equal(parseProcessInfo("__OD_DONE__").ok, false);
});

test("system overview parses load, memory, swap, GPU and hardware details", () => {
  assertShellSyntax(buildOverviewCommand());
  const linux = parseOverview([
    "__OD_HOST__",
    "prod-01",
    "__OD_KERNEL__",
    "Linux 6.8.0 x86_64",
    "__OD_ARCH__",
    "x86_64",
    "__OD_CORES__",
    "8",
    "__OD_LOAD__",
    "0.42 0.31 0.18 1/512 12345",
    "__OD_MEM__",
    "MemTotal:       16384000 kB",
    "MemFree:         2048000 kB",
    "MemAvailable:    8192000 kB",
    "Buffers:          512000 kB",
    "Cached:          4096000 kB",
    "__OD_SWAP__",
    "Filename\tType\tSize\tUsed\tPriority",
    "/swapfile\tfile\t2097152\t524288\t-2",
    "__OD_CPU__",
    "model name\t: AMD EPYC 7B13",
    "__OD_GPU__",
    "NVIDIA A10, 23028, 1024, 535.104.05, 62, 45",
    "01:00.0 VGA compatible controller: NVIDIA Corporation GA102 [GeForce RTX 3090]"
  ].join("\n"));
  assert.equal(linux.host, "prod-01");
  assert.equal(linux.cpuModel, "AMD EPYC 7B13");
  assert.equal(linux.cores, 8);
  assert.deepEqual(linux.load, { one: 0.42, five: 0.31, fifteen: 0.18 });
  assert.equal(linux.memory.totalBytes, 16384000 * 1024);
  assert.equal(linux.memory.availableBytes, 8192000 * 1024);
  assert.equal(linux.swap.totalBytes, 2 * 1024 ** 3);
  assert.equal(linux.swap.usedBytes, 512 * 1024 ** 2);
  assert.equal(linux.gpu.length, 2);
  assert.equal(linux.gpu[0].name, "NVIDIA A10");
  assert.equal(linux.gpu[0].memoryTotalBytes, 23028 * 1024 * 1024);
  assert.equal(linux.gpu[0].driver, "535.104.05");
  assert.equal(linux.gpu[0].temperatureC, 62);
  assert.equal(linux.gpu[0].fanPercent, 45);
  assert.equal(linux.gpu[1].temperatureC, null);
  assert.equal(linux.gpu[1].fanPercent, null);
  assert.equal(linux.hardware.architecture, "x86_64");

  const mac = parseOverview([
    "__OD_HOST__",
    "mac-dev",
    "__OD_KERNEL__",
    "Darwin 24.0.0 arm64",
    "__OD_ARCH__",
    "arm64",
    "__OD_CORES__",
    "10",
    "__OD_LOAD__",
    "{ 1.20 1.10 0.90 }",
    "__OD_MEM__",
    "17179869184",
    "Mach Virtual Memory Statistics: (page size of 16384 bytes)",
    "Pages free:                               1000.",
    "Pages inactive:                           2000.",
    "Pages speculative:                         500.",
    "__OD_SWAP__",
    "vm.swapusage: total = 2048.00M  used = 512.00M  free = 1536.00M  (encrypted)",
    "__OD_CPU__",
    "Apple M2 Pro",
    "__OD_GPU__",
    "Chipset Model: Apple M2 Pro",
    "VRAM (Total): 16 GB",
    "Metal Support: Metal 3"
  ].join("\n"));
  assert.equal(mac.memory.totalBytes, 17179869184);
  assert.equal(mac.memory.availableBytes, 3500 * 16384);
  assert.equal(mac.swap.totalBytes, 2048 * 1024 ** 2);
  assert.equal(mac.gpu[0].name, "Apple M2 Pro");
  assert.equal(mac.gpu[0].memoryTotalBytes, 16 * 1024 ** 3);
  assert.equal(mac.gpu[0].driver, "Metal 3");
  assert.equal(mac.gpu[0].temperatureC, null);
  assert.equal(mac.gpu[0].fanPercent, null);
});

test("storage parser handles Linux and macOS mounts, inode usage, swap and backups", () => {
  assertShellSyntax(buildStorageCommand());
  const linux = parseStorage([
    "__OD_DF__",
    "Filesystem     1024-blocks     Used Available Capacity Mounted on",
    "/dev/sda1         102400000 40960000  61440000      40% /",
    "tmpfs               1024000   102400    921600      10% /run",
    "/dev/sdb1         204800000 102400000 102400000     50% /mnt/data",
    "__OD_INODES__",
    "Filesystem       Inodes  IUsed   IFree IUse% Mounted on",
    "/dev/sda1       6400000 640000 5760000   10% /",
    "/dev/sdb1      12800000 128000 12672000    1% /mnt/data",
    "__OD_MOUNTS__",
    "/dev/sda1 / ext4 rw,relatime 0 0",
    "/dev/sdb1 /mnt/data ext4 ro,noatime 0 0",
    "__OD_SWAP__",
    "Filename\tType\tSize\tUsed\tPriority",
    "/swapfile\tfile\t2097152\t524288\t-2",
    "__OD_BACKUPS__",
    "BACKUP_ITEM=fstab-20261227120000-abcdef.bak|2048|1798360000|/etc/fstab|fstab",
    "BACKUP_ITEM=network-netplan-eth0-20261227120000-abcdef.bak|512|1798360100|/etc/netplan/90-orbitdesk-eth0.yaml|netplan"
  ].join("\n"));
  assert.equal(linux.mounts.length, 2);
  assert.equal(linux.mounts[0].mountpoint, "/");
  assert.equal(linux.mounts[0].fstype, "ext4");
  assert.equal(linux.mounts[0].inodeUsePercent, 10);
  assert.equal(linux.mounts[1].readOnly, true);
  assert.equal(linux.mounts[1].inodeTotal, 12800000);
  assert.equal(linux.swapDevices[0].name, "/swapfile");
  assert.equal(linux.backups.length, 1);
  assert.equal(linux.backups[0].backend, "storage");

  const mac = parseStorage([
    "__OD_DF__",
    "Filesystem     1024-blocks      Used Available Capacity  Mounted on",
    "/dev/disk1s1   244810132  10998236  30288416    27%    /",
    "devfs                195       195         0   100%    /dev",
    "__OD_INODES__",
    "Filesystem     512-blocks      Used Available Capacity iused     ifree %iused  Mounted on",
    "/dev/disk1s1   489620264  21996472  60576832    27%  425827 302884160    0%   /",
    "__OD_MOUNTS__",
    "/dev/disk1s1 on / (apfs, sealed, local, read-only, journaled)",
    "__OD_SWAP__",
    "vm.swapusage: total = 1024.00M  used = 256.00M  free = 768.00M",
    "__OD_BACKUPS__"
  ].join("\n"));
  assert.equal(mac.mounts.length, 1);
  assert.equal(mac.mounts[0].fstype, "apfs");
  assert.equal(mac.mounts[0].readOnly, true);
  assert.equal(mac.mounts[0].inodeTotal, 425827 + 302884160);
  assert.equal(mac.swap.totalBytes, 1024 * 1024 ** 2);
});

test("storage, service, container and network write builders enforce safe inputs", () => {
  const mount = buildMountCommand({
    device: "/dev/sdb1",
    mountpoint: "/mnt/data",
    fstype: "ext4",
    options: "defaults,noatime",
    persist: true
  });
  assertShellSyntax(mount.command);
  assert.match(mount.command, /mount -t "\$fstype" -o "\$options"/);
  assert.match(mount.command, /\/etc\/fstab/);
  assert.throws(() => buildMountCommand({
    device: "/dev/sdb1; rm -rf /",
    mountpoint: "/mnt/data",
    fstype: "ext4"
  }));
  assert.throws(() => buildMountCommand({
    device: "/dev/sdb1",
    mountpoint: "/etc",
    fstype: "ext4"
  }));
  assert.throws(() => buildMountCommand({
    device: "/dev/sdb1",
    mountpoint: "/mnt/data",
    fstype: "ext4",
    options: "bind"
  }));
  const tmpfs = buildMountCommand({
    device: "tmpfs",
    mountpoint: "/mnt/ram",
    fstype: "tmpfs",
    options: "size=512M,noatime"
  });
  assertShellSyntax(tmpfs.command);
  assert.equal(tmpfs.device, "tmpfs");
  assertShellSyntax(buildUnmountCommand("/mnt/data").command);

  const swapCreate = buildSwapCreateCommand({ path: "/swapfile", sizeMb: 512 });
  assertShellSyntax(swapCreate.command);
  assert.match(swapCreate.command, /mkswap/);
  assert.throws(() => buildSwapCreateCommand({ path: "/etc/swap", sizeMb: 512 }));
  assert.throws(() => buildSwapCreateCommand({ path: "/swapfile", sizeMb: 1 }));
  assertShellSyntax(buildSwapRemoveCommand("/swapfile").command);
  assertShellSyntax(buildRollbackCommand("fstab-20261227120000-abcdef.bak").command);
  assert.throws(() => buildRollbackCommand("../../etc/passwd"));

  const service = buildServiceActionCommand("nginx.service", "restart");
  assertShellSyntax(service.command);
  assert.equal(service.unit, "nginx.service");
  assert.throws(() => buildServiceActionCommand("nginx.service; rm -rf /", "restart"));
  assert.throws(() => buildServiceActionCommand("nginx.service", "mask"));
  assert.deepEqual(parseServiceAction("__OD_ACTIVE__\nactive\n", "nginx.service", "restart"), {
    unit: "nginx.service",
    action: "restart",
    active: "active"
  });

  const container = buildContainerActionCommand("api-1", "restart");
  assertShellSyntax(container.command);
  assert.throws(() => buildContainerActionCommand("api;rm", "restart"));
  const logs = buildContainerLogsCommand("api-1", 200);
  assertShellSyntax(logs.command);
  assert.equal(parseContainerLogs("line one\nline two\n", "api-1").logs, "line one\nline two\n");

  const netplan = buildNetworkConfigApplyCommand({
    backend: "netplan",
    interface: "eth0",
    mode: "static",
    address: "10.0.0.10",
    prefix: 24,
    gateway: "10.0.0.1",
    dns: ["1.1.1.1", "8.8.8.8"]
  });
  assertShellSyntax(netplan.command);
  assert.match(netplan.command, /addresses: \[10\.0\.0\.10\/24\]/);
  assert.match(netplan.command, /netplan generate/);
  const networkd = buildNetworkConfigApplyCommand({
    backend: "systemd-networkd",
    interface: "eth0",
    mode: "dhcp"
  });
  assertShellSyntax(networkd.command);
  assert.match(networkd.command, /DHCP=yes/);
  const nm = buildNetworkConfigApplyCommand({
    backend: "networkmanager",
    interface: "eth0",
    mode: "static",
    address: "10.0.0.10",
    prefix: 24,
    gateway: "10.0.0.1",
    dns: ["1.1.1.1"]
  });
  assertShellSyntax(nm.command);
  assert.match(nm.command, /nmcli connection modify/);
  assert.throws(() => buildNetworkConfigApplyCommand({
    backend: "netplan",
    interface: "eth0;rm",
    mode: "dhcp"
  }));
  assert.throws(() => buildNetworkConfigApplyCommand({
    backend: "netplan",
    interface: "eth0",
    mode: "static",
    address: "999.1.1.1",
    prefix: 24
  }));
  assert.throws(() => buildNetworkConfigApplyCommand({
    backend: "netplan",
    interface: "eth0",
    mode: "static",
    address: "10.0.0.10",
    prefix: 24,
    dns: ["bad-dns"]
  }));
  assertShellSyntax(buildNetworkConfigRollbackCommand("network-netplan-eth0-20261227120000-abcdef.bak").command);
  assertShellSyntax(buildNetworkConfigStatusCommand());
});

test("network config status parser reports backend, interfaces, config files and backups", () => {
  const status = parseNetworkConfigStatus([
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
  ].join("\n"));
  assert.equal(status.backend, "netplan");
  assert.equal(status.writable, true);
  assert.equal(status.interfaces[0].name, "eth0");
  assert.equal(status.interfaces[0].addresses[0].cidr, "10.0.0.8/24");
  assert.deepEqual(status.configFiles, ["/etc/netplan/90-orbitdesk-eth0.yaml"]);
  assert.equal(status.backups[0].interfaceName, "eth0");
  assert.equal(status.backups[0].reload, "netplan");
});

test("compose and container inspect commands parse project and detail data safely", () => {
  assertShellSyntax(buildComposeStatusCommand());
  const jsonProjects = parseComposeStatus([
    "__OD_COMPOSE__",
    JSON.stringify([
      {
        Name: "orbit-stack",
        Status: "running(2)",
        ConfigFiles: "/srv/orbit/docker-compose.yml,/srv/orbit/docker-compose.prod.yml",
        WorkingDir: "/srv/orbit"
      }
    ])
  ].join("\n"));
  assert.equal(jsonProjects.available, true);
  assert.equal(jsonProjects.projects.length, 1);
  assert.equal(jsonProjects.projects[0].name, "orbit-stack");
  assert.equal(jsonProjects.projects[0].status, "running(2)");
  assert.deepEqual(jsonProjects.projects[0].configFiles, [
    "/srv/orbit/docker-compose.yml",
    "/srv/orbit/docker-compose.prod.yml"
  ]);
  const plainProjects = parseComposeStatus([
    "__OD_COMPOSE__",
    "NAME STATUS CONFIG FILES",
    "web running(1) /srv/web/compose.yml"
  ].join("\n"));
  assert.equal(plainProjects.projects[0].name, "web");
  assert.equal(plainProjects.projects[0].status, "running(1)");
  assert.equal(plainProjects.projects[0].configFiles[0], "/srv/web/compose.yml");
  assert.equal(parseComposeStatus("__OD_COMPOSE__\n__OD_NO_DOCKER__").available, false);
  assert.equal(parseComposeStatus("__OD_COMPOSE__\n__OD_NO_COMPOSE__").available, false);

  const inspect = buildContainerInspectCommand("abc123");
  assertShellSyntax(inspect.command);
  assert.throws(() => buildContainerInspectCommand("abc;rm"));
  const detail = parseContainerInspect([
    "/api|running|true|2026-12-27T10:00:00Z|0001-01-01T00:00:00Z|2|ghcr.io/example/api:1.2|/app|unless-stopped|172.18.0.5"
  ].join("\n"), "abc123");
  assert.equal(detail.ok, true);
  assert.equal(detail.name, "api");
  assert.equal(detail.status, "running");
  assert.equal(detail.running, true);
  assert.equal(detail.restartCount, 2);
  assert.equal(detail.image, "ghcr.io/example/api:1.2");
  assert.equal(detail.restartPolicy, "unless-stopped");
  assert.equal(detail.ipAddress, "172.18.0.5");
  assert.equal(parseContainerInspect("", "abc123").ok, false);
});

test("block device inventory parses disks, LVM and encrypted volumes", () => {
  assertShellSyntax(buildBlockDevicesCommand());
  const inventory = parseBlockDevices([
    "__OD_LSBLK__",
    'NAME="sda" TYPE="disk" FSTYPE="" SIZE="500107862016" MOUNTPOINT=""',
    'NAME="sda1" TYPE="part" FSTYPE="LVM2_member" SIZE="499122176000" MOUNTPOINT=""',
    'NAME="vg0-root" TYPE="lvm" FSTYPE="ext4" SIZE="104857600000" MOUNTPOINT="/"',
    'NAME="nvme0n1p2" TYPE="part" FSTYPE="crypto_LUKS" SIZE="209715200000" MOUNTPOINT=""',
    'NAME="cryptdata" TYPE="crypt" FSTYPE="xfs" SIZE="209715200000" MOUNTPOINT="/mnt/data"'
  ].join("\n"));
  assert.equal(inventory.ok, true);
  assert.equal(inventory.devices.length, 5);
  assert.equal(inventory.devices[0].name, "sda");
  assert.equal(inventory.devices[0].sizeBytes, 500107862016);
  assert.equal(inventory.devices[1].isLvm, true);
  assert.equal(inventory.devices[2].isLvm, true);
  assert.equal(inventory.devices[2].mountpoint, "/");
  assert.equal(inventory.devices[3].isEncrypted, true);
  assert.equal(inventory.devices[4].isEncrypted, true);
  assert.deepEqual(inventory.counts, { total: 5, lvm: 2, encrypted: 2 });
  assert.deepEqual(parseBlockDevices("__OD_LSBLK__\n").devices, []);
  assert.deepEqual(parseBlockDevices("").devices, []);
});

test("routing inventory parses backend, VLANs and route entries safely", () => {
  assertShellSyntax(buildRoutingCommand());
  const routing = parseRoutingInfo([
    "__OD_BACKEND__",
    "networkmanager",
    "__OD_VLANS__",
    "5: eth0.10@eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc noqueue state UP mode DEFAULT group default qlen 1000",
    "    link/ether 52:54:00:aa:bb:cc brd ff:ff:ff:ff:ff:ff promiscuity 0 minmtu 0 maxmtu 65535",
    "    vlan protocol 802.1Q id 10 <REORDER_HDR> addrgenmode eui64",
    "__OD_ROUTES__",
    "default via 10.0.0.1 dev eth0 proto dhcp metric 100",
    "10.10.0.0/24 via 10.0.0.2 dev eth0 proto static metric 50",
    "10.0.0.0/24 dev eth0 proto kernel scope link src 10.0.0.8 metric 100"
  ].join("\n"));
  assert.equal(routing.ok, true);
  assert.equal(routing.backend, "networkmanager");
  assert.equal(routing.vlans.length, 1);
  assert.deepEqual(routing.vlans[0], {
    name: "eth0.10",
    parent: "eth0",
    id: 10,
    state: "up",
    flags: ["BROADCAST", "MULTICAST", "UP", "LOWER_UP"]
  });
  assert.equal(routing.routes.length, 3);
  assert.equal(routing.routes[0].destination, "default");
  assert.equal(routing.routes[0].via, "10.0.0.1");
  assert.equal(routing.routes[0].device, "eth0");
  assert.equal(routing.routes[0].metric, 100);
  assert.equal(routing.routes[1].destination, "10.10.0.0/24");
  assert.equal(routing.routes[1].protocol, "static");
  assert.equal(routing.routes[2].scope, "link");
  assert.equal(routing.routes[2].source, "10.0.0.8");
  assert.equal(parseRoutingInfo("__OD_BACKEND__\nunsupported\n__OD_VLANS__\n__OD_ROUTES__").backend, "unsupported");
});

test("container batch ids validate uniqueness and limits", () => {
  assert.deepEqual(normalizeContainerBatchIds(["api-1", "api-2", "api-1"]), ["api-1", "api-2"]);
  assert.throws(() => normalizeContainerBatchIds([]));
  assert.throws(() => normalizeContainerBatchIds(["bad;id"]));
  assert.throws(() => normalizeContainerBatchIds(Array.from({ length: 51 }, (_, index) => `c${index}`)));
  assert.throws(() => normalizeContainerBatchIds(
    Array.from({ length: 21 }, (_, index) => `c${index}`),
    { max: 20 }
  ));
  assert.equal(normalizeContainerBatchIds(["api-1"], { max: 20 }).length, 1);
});

test("process threads and connections commands parse Linux and lsof output", () => {
  assertShellSyntax(buildProcessThreadsCommand(101));
  assertShellSyntax(buildProcessConnectionsCommand(101));
  assert.throws(() => buildProcessThreadsCommand(1));
  assert.throws(() => buildProcessConnectionsCommand("bad"));

  const threads = parseProcessThreads([
    "__OD_THREADS__",
    "THREAD=101|Ssl|sshd",
    "THREAD=102|S|sshd"
  ].join("\n"), 101);
  assert.equal(threads.ok, true);
  assert.equal(threads.pid, 101);
  assert.deepEqual(threads.threads, [
    { tid: 101, state: "Ssl", command: "sshd" },
    { tid: 102, state: "S", command: "sshd" }
  ]);
  const psThreads = parseProcessThreads("101 Ssl sshd\n102 S worker\n", 101);
  assert.equal(psThreads.threads.length, 2);
  assert.equal(psThreads.threads[1].command, "worker");

  const ssConnections = parseProcessConnections([
    "__OD_CONNECTIONS__",
    'tcp ESTAB 0 0 10.0.0.2:22 10.0.0.5:54321 users:(("sshd",pid=101,fd=3))',
    'udp UNCONN 0 0 127.0.0.53%lo:53 0.0.0.0:* users:(("systemd-resolve",pid=101,fd=12))'
  ].join("\n"), 101);
  assert.equal(ssConnections.ok, true);
  assert.equal(ssConnections.connections.length, 2);
  assert.deepEqual(ssConnections.connections[0], {
    protocol: "tcp",
    state: "ESTAB",
    local: "10.0.0.2:22",
    remote: "10.0.0.5:54321",
    process: "sshd"
  });
  assert.equal(ssConnections.connections[1].protocol, "udp");

  const lsofConnections = parseProcessConnections([
    "COMMAND PID USER FD TYPE DEVICE SIZE/OFF NODE NAME",
    "sshd 101 root 3u IPv4 12345 0t0 TCP 10.0.0.2:22->10.0.0.5:54321 (ESTABLISHED)"
  ].join("\n"), 101);
  assert.equal(lsofConnections.connections.length, 1);
  assert.deepEqual(lsofConnections.connections[0], {
    protocol: "tcp",
    state: "ESTABLISHED",
    local: "10.0.0.2:22",
    remote: "10.0.0.5:54321",
    process: "sshd"
  });
});

test("compose lifecycle builders validate project, config files and actions", () => {
  assert.equal(normalizeComposeProject("orbit-stack"), "orbit-stack");
  assert.throws(() => normalizeComposeProject("../bad"));
  assert.throws(() => normalizeComposeProject("bad project"));
  assert.deepEqual(
    normalizeComposeConfigFiles(["/srv/orbit/docker-compose.yml", "/srv/orbit/docker-compose.prod.yml"]),
    ["/srv/orbit/docker-compose.yml", "/srv/orbit/docker-compose.prod.yml"]
  );
  assert.throws(() => normalizeComposeConfigFiles([]));
  assert.throws(() => normalizeComposeConfigFiles(["relative.yml"]));
  assert.throws(() => normalizeComposeConfigFiles(["/srv/../etc/passwd"]));
  assert.equal(normalizeComposeAction("UP"), "up");
  assert.throws(() => normalizeComposeAction("rm"));
  assert.equal(normalizeComposeBatchAction("recreate"), "recreate");
  assert.throws(() => normalizeComposeBatchAction("down"));
  assert.deepEqual(
    normalizeComposeBatchItems([
      {
        project: "orbit-stack",
        configFiles: ["/srv/orbit/docker-compose.yml"]
      }
    ]),
    [{
      project: "orbit-stack",
      configFiles: ["/srv/orbit/docker-compose.yml"]
    }]
  );
  assert.throws(() => normalizeComposeBatchItems([]));
  assert.throws(() => normalizeComposeBatchItems([
    { project: "orbit-stack", configFiles: ["/srv/orbit/docker-compose.yml"] },
    { project: "orbit-stack", configFiles: ["/srv/orbit/docker-compose.yml"] }
  ]));
  assert.throws(() => normalizeComposeBatchItems(
    Array.from({ length: 11 }, (_, index) => ({
      project: `project${index}`,
      configFiles: ["/srv/orbit/docker-compose.yml"]
    }))
  ));

  const up = buildComposeActionCommand({
    project: "orbit-stack",
    configFiles: ["/srv/orbit/docker-compose.yml", "/srv/orbit/docker-compose.prod.yml"],
    action: "up"
  });
  assertShellSyntax(up.command);
  assert.match(up.command, /docker compose -p 'orbit-stack' -f '\/srv\/orbit\/docker-compose\.yml' -f '\/srv\/orbit\/docker-compose\.prod\.yml' up -d/);
  assert.match(up.command, /docker-compose -p 'orbit-stack'/);
  assert.match(up.command, /exit 127/);

  const down = buildComposeActionCommand({
    project: "orbit-stack",
    configFiles: ["/srv/orbit/docker-compose.yml"],
    action: "down"
  });
  assertShellSyntax(down.command);
  assert.match(down.command, / down$/m);
  assert.doesNotMatch(down.command, /--remove-orphans/);
  const build = buildComposeActionCommand({
    project: "orbit-stack",
    configFiles: ["/srv/orbit/docker-compose.yml"],
    action: "build"
  });
  assertShellSyntax(build.command);
  assert.match(build.command, / build$/m);
  const recreate = buildComposeActionCommand({
    project: "orbit-stack",
    configFiles: ["/srv/orbit/docker-compose.yml"],
    action: "recreate"
  });
  assertShellSyntax(recreate.command);
  assert.match(recreate.command, / up -d --force-recreate$/m);
  assert.throws(() => buildComposeActionCommand({
    project: "orbit-stack",
    configFiles: ["/srv/orbit/docker-compose.yml; rm -rf /"],
    action: "down"
  }));
});

test("remote system command builders pass basic POSIX shell syntax checks", () => {
  assertShellSyntax(buildNetworkInfoCommand());
});
