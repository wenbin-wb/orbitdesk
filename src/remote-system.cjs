const crypto = require("node:crypto");
const net = require("node:net");
const { shellSingleQuote } = require("./shared/shell.cjs");

const MAX_LOG_LINES = 400;
const MAX_LISTENERS = 160;
const MAX_ROUTES = 120;
const COMPOSE_CONFIG_MAX_FILES = 16;
const COMPOSE_CONFIG_MAX_FILE_BYTES = 128 * 1024;
const COMPOSE_CONFIG_MAX_TOTAL_BYTES = 512 * 1024;
const COMPOSE_SNAPSHOT_MAX_COUNT = 100;
const COMPOSE_DIFF_MAX_FILE_BYTES = 48 * 1024;
const COMPOSE_DIFF_MAX_FILE_LINES = 260;
const COMPOSE_DIFF_MAX_TOTAL_BYTES = 128 * 1024;
const COMPOSE_DIFF_MAX_TOTAL_LINES = 600;
const COMPOSE_SNAPSHOT_ROOT = "/var/lib/orbitdesk/compose-snapshots";
const COMPOSE_CONFIG_LIMITS = Object.freeze({
  maxFiles: COMPOSE_CONFIG_MAX_FILES,
  maxFileBytes: COMPOSE_CONFIG_MAX_FILE_BYTES,
  maxTotalBytes: COMPOSE_CONFIG_MAX_TOTAL_BYTES,
  maxDiffFileBytes: COMPOSE_DIFF_MAX_FILE_BYTES,
  maxDiffFileLines: COMPOSE_DIFF_MAX_FILE_LINES,
  maxDiffTotalBytes: COMPOSE_DIFF_MAX_TOTAL_BYTES,
  maxDiffTotalLines: COMPOSE_DIFF_MAX_TOTAL_LINES
});
const COMPOSE_CONFIG_FORBIDDEN_ROOTS = [
  "/etc",
  "/proc",
  "/sys",
  "/dev",
  "/boot",
  "/usr",
  "/bin",
  "/sbin",
  "/lib",
  "/lib64",
  "/run",
  "/var/run",
  "/snap",
  "/var/lib/orbitdesk"
];

function stripControl(value) {
  return String(value ?? "")
    .replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, "")
    .replace(/\r/g, "")
    .replace(/\u0000/g, "");
}

function normalizeNetworkHost(input) {
  const raw = String(input || "").trim().replace(/\.$/, "");
  if (!raw || raw.length > 253 || /[\s\u0000-\u001f\u007f]/.test(raw)) {
    throw new Error("目标主机格式无效");
  }
  if (net.isIP(raw)) return raw;
  const labels = raw.split(".");
  const valid = labels.every((label) =>
    label.length >= 1 &&
    label.length <= 63 &&
    /^[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?$/.test(label)
  );
  if (!valid) throw new Error("目标主机仅允许 IPv4、IPv6 或有效域名");
  return raw.toLowerCase();
}

function validateNetworkTarget(input = {}) {
  const source = typeof input === "string" ? { host: input } : input;
  const host = normalizeNetworkHost(source.host);
  let port = null;
  if (source.port !== undefined && source.port !== null && source.port !== "") {
    const numeric = Number(source.port);
    if (!Number.isInteger(numeric) || numeric < 1 || numeric > 65535) {
      throw new Error("端口必须是 1-65535 的整数");
    }
    port = numeric;
  }
  return { host, port };
}

function normalizeTimezone(input) {
  const timezone = String(input || "").trim();
  if (!timezone ||
      timezone.length > 80 ||
      !/^[A-Za-z0-9_+\-./]+$/.test(timezone) ||
      timezone.startsWith("/") ||
      timezone.includes("..") ||
      timezone.includes("//")) {
    throw new Error("时区名称无效");
  }
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: timezone }).format(new Date(0));
  } catch {
    throw new Error("时区名称不在当前系统的 IANA 时区数据库中");
  }
  return timezone;
}

function splitMarkedSections(stdout, markers) {
  const allowed = new Set(markers);
  const sections = Object.fromEntries(markers.map((marker) => [marker, []]));
  let current = "";
  for (const rawLine of stripControl(stdout).split("\n")) {
    const line = rawLine.replace(/\s+$/, "");
    const match = line.match(/^__OD_([A-Z_]+)__$/);
    if (match && allowed.has(match[1])) {
      current = match[1];
      continue;
    }
    if (current) sections[current].push(line);
  }
  return sections;
}

function compactLines(value, limit = MAX_LOG_LINES) {
  return stripControl(value)
    .split("\n")
    .map((line) => line.replace(/\s+$/, ""))
    .filter((line) => line.trim())
    .slice(0, limit);
}

function netmaskToPrefix(mask) {
  const value = String(mask || "").trim().toLowerCase();
  if (/^\d+$/.test(value)) {
    return Math.min(32, Math.max(0, Number(value)));
  }
  if (/^0x[0-9a-f]{8}$/.test(value)) {
    const numeric = Number.parseInt(value.slice(2), 16);
    let prefix = 0;
    for (let bit = 31; bit >= 0; bit -= 1) {
      if ((numeric >>> bit) & 1) prefix += 1;
      else break;
    }
    return prefix;
  }
  const octets = value.split(".").map((item) => Number(item));
  if (octets.length === 4 && octets.every((item) => Number.isInteger(item))) {
    return octets.reduce((total, octet) => {
      let count = 0;
      for (let bit = 7; bit >= 0; bit -= 1) {
        if ((octet >> bit) & 1) count += 1;
        else break;
      }
      return total + count;
    }, 0);
  }
  return null;
}

function ensureInterface(map, name) {
  const normalized = String(name || "").trim();
  if (!normalized) return null;
  if (!map.has(normalized)) {
    map.set(normalized, {
      name: normalized,
      state: "unknown",
      mtu: null,
      mac: "",
      flags: [],
      addresses: []
    });
  }
  return map.get(normalized);
}

function addInterfaceAddress(iface, family, address, prefix, scope = "") {
  if (!iface || !address) return;
  const suffix = Number.isInteger(prefix) ? `/${prefix}` : "";
  const key = `${family}|${address}${suffix}`;
  if (iface.addresses.some((item) =>
    `${item.family}|${item.address}${Number.isInteger(item.prefix) ? `/${item.prefix}` : ""}` === key
  )) return;
  iface.addresses.push({
    family,
    address,
    prefix: Number.isInteger(prefix) ? prefix : null,
    cidr: `${address}${suffix}`,
    scope: String(scope || "")
  });
}

function parseLinks(interfaces, lines = []) {
  let macInterface = null;
  for (const line of lines) {
    const linux = line.match(/^\d+:\s+([^:@\s]+)(?:@[^:\s]+)?:\s+<([^>]*)>(.*)$/);
    if (linux) {
      const iface = ensureInterface(interfaces, linux[1]);
      const flags = linux[2].split(",").filter(Boolean);
      const rest = linux[3] || "";
      iface.flags = flags;
      const stateMatch = rest.match(/\bstate\s+([A-Za-z0-9_-]+)/i);
      iface.state = stateMatch
        ? stateMatch[1].toLowerCase()
        : flags.includes("UP")
          ? "up"
          : "down";
      const mtu = rest.match(/\bmtu\s+(\d+)/i);
      if (mtu) iface.mtu = Number(mtu[1]) || null;
      const mac = rest.match(/\blink\/(?:ether|ieee802\.15\.4)\s+([0-9A-Fa-f:.-]+)/i);
      iface.mac = mac ? mac[1].toLowerCase() : "";
      macInterface = null;
      continue;
    }
    const darwinHeader = line.match(/^([A-Za-z0-9_.:-]+):\s+flags=\d+(?:<([^>]*)>)?\s+mtu\s+(\d+)/);
    if (darwinHeader) {
      const iface = ensureInterface(interfaces, darwinHeader[1]);
      const flags = String(darwinHeader[2] || "").split(",").filter(Boolean);
      iface.flags = flags;
      iface.mtu = Number(darwinHeader[3]) || null;
      iface.state = flags.includes("UP") ? "up" : "down";
      macInterface = iface;
      continue;
    }
    if (!macInterface || !/^\s+/.test(line)) {
      macInterface = null;
      continue;
    }
    const status = line.match(/\bstatus:\s+([A-Za-z]+)/i);
    if (status) {
      macInterface.state = status[1].toLowerCase();
      continue;
    }
    const ipv4 = line.match(/\binet\s+([0-9.]+)(?:\s+netmask\s+(\S+))?/);
    if (ipv4) {
      addInterfaceAddress(macInterface, "ipv4", ipv4[1], netmaskToPrefix(ipv4[2]));
      continue;
    }
    const ipv6 = line.match(/\binet6\s+([^\s%]+)(?:%\S+)?(?:\s+prefixlen\s+(\d+))?/);
    if (ipv6) {
      addInterfaceAddress(macInterface, "ipv6", ipv6[1], Number(ipv6[2]) || null);
      continue;
    }
    const ether = line.match(/\bether\s+([0-9A-Fa-f:.-]+)/);
    if (ether) macInterface.mac = ether[1].toLowerCase();
  }
}

function parseLinuxAddresses(interfaces, lines = []) {
  for (const line of lines) {
    const match = line.match(/^\d+:\s+([^:@\s]+)(?:@\S+)?\s+(inet6?)\s+([^/\s]+)\/(\d+)(.*)$/);
    if (!match) continue;
    const iface = ensureInterface(interfaces, match[1]);
    const scope = match[5].match(/\bscope\s+([A-Za-z0-9_-]+)/i);
    addInterfaceAddress(
      iface,
      match[2] === "inet6" ? "ipv6" : "ipv4",
      match[3],
      Number(match[4]),
      scope?.[1] || ""
    );
  }
}

function parseRoutes(lines = []) {
  const routes = lines
    .map((line) => line.trim())
    .filter((line) =>
      line &&
      !/^Routing tables?/i.test(line) &&
      !/^Internet6?:/i.test(line) &&
      !/^Destination\s+/i.test(line) &&
      !/^Kernel IP routing table/i.test(line)
    )
    .slice(0, MAX_ROUTES);
  const defaultGateways = [];
  for (const line of routes) {
    const linux = line.match(/^default\s+via\s+(\S+)(?:\s+dev\s+(\S+))?/i);
    if (linux) {
      defaultGateways.push({ gateway: linux[1], interface: linux[2] || "" });
      continue;
    }
    const tokens = line.split(/\s+/);
    if (tokens[0]?.toLowerCase() === "default" && net.isIP(tokens[1] || "")) {
      const interfaceName = tokens.slice(2).find((token) =>
        /^(?:en|eth|utun|bridge|wl|lo|ppp|tun|tap|awdl|llw)[A-Za-z0-9_.:-]*$/i.test(token)
      ) || tokens[3] || "";
      defaultGateways.push({
        gateway: tokens[1],
        interface: interfaceName
      });
    }
  }
  return { routes, defaultGateways };
}

function parseDns(lines = []) {
  const servers = [];
  const search = [];
  const options = [];
  for (const line of lines) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const parts = trimmed.split(/\s+/);
    const key = parts.shift()?.toLowerCase();
    if (key === "nameserver" && parts[0]) servers.push(parts[0]);
    else if ((key === "search" || key === "domain") && parts.length) search.push(...parts);
    else if (key === "options" && parts.length) options.push(...parts);
  }
  return {
    servers: [...new Set(servers)],
    search: [...new Set(search)],
    options: [...new Set(options)]
  };
}

function parseListeners(lines = []) {
  const listeners = [];
  const seen = new Set();
  for (const rawLine of lines) {
    const line = rawLine.trim();
    if (!line ||
        /^Netid\b/i.test(line) ||
        /^Proto\b/i.test(line) ||
        /^Active Internet/i.test(line) ||
        /^tcp\s+LISTEN\s+\d+\s+\d+\s+Local Address/i.test(line)) {
      continue;
    }
    const tokens = line.split(/\s+/);
    const protocol = (tokens[0] || "").toLowerCase().replace(/(tcp|udp)[46]?/i, "$1");
    if (!["tcp", "udp"].includes(protocol)) continue;
    let address = "";
    let port = null;
    let state = "";
    let processName = "";

    if (line.startsWith(`${tokens[0]} LISTEN`) || line.startsWith(`${tokens[0]} UNCONN`)) {
      state = tokens[1] || "";
      const local = tokens[4] || "";
      const match = local.match(/^(.*):(\d+)$/);
      if (match) {
        address = match[1];
        port = Number(match[2]);
      }
      const user = line.match(/users:\(\("([^"]+)"/);
      if (user) processName = user[1];
    } else {
      const local = tokens[3] || "";
      state = tokens.find((token) => /^(LISTEN|ESTABLISHED|UNCONN)$/i.test(token)) || "";
      const colon = local.match(/^(.*):(\d+)$/);
      const dot = !colon && local.match(/^(.*)\.(\d+)$/);
      if (colon) {
        address = colon[1];
        port = Number(colon[2]);
      } else if (dot) {
        address = dot[1];
        port = Number(dot[2]);
      }
      const owner = line.match(/\s(\d+)\/([^\s]+)$/);
      if (owner) processName = owner[2];
    }
    if (!Number.isInteger(port) || port < 1 || port > 65535) continue;
    const normalizedAddress = address === "*" || address === "0.0.0.0"
      ? "0.0.0.0"
      : address === "::"
        ? "::"
        : address || "—";
    const key = `${protocol}|${normalizedAddress}|${port}|${processName}`;
    if (seen.has(key)) continue;
    seen.add(key);
    listeners.push({
      protocol,
      address: normalizedAddress,
      port,
      state,
      process: processName
    });
    if (listeners.length >= MAX_LISTENERS) break;
  }
  listeners.sort((left, right) => left.port - right.port || left.protocol.localeCompare(right.protocol));
  return listeners;
}

function buildNetworkInfoCommand() {
  return [
    "printf '__OD_HOST__\\n'; hostname 2>/dev/null || uname -n 2>/dev/null || true",
    "printf '__OD_KERNEL__\\n'; uname -srm 2>/dev/null || true",
    "printf '__OD_LINKS__\\n'; { if command -v ip >/dev/null 2>&1; then ip -o link show 2>/dev/null; elif command -v ifconfig >/dev/null 2>&1; then ifconfig -a 2>/dev/null; fi; } | head -n 180",
    "printf '__OD_ADDRS__\\n'; { if command -v ip >/dev/null 2>&1; then ip -o addr show 2>/dev/null; fi; } | head -n 240",
    "printf '__OD_ROUTES__\\n'; { if command -v ip >/dev/null 2>&1; then ip route show 2>/dev/null; elif command -v netstat >/dev/null 2>&1; then netstat -rn 2>/dev/null; fi; } | head -n 120",
    "printf '__OD_DNS__\\n'; if [ -r /etc/resolv.conf ]; then grep -E '^(nameserver|domain|search|options)[[:space:]]' /etc/resolv.conf 2>/dev/null | head -n 80; fi",
    "printf '__OD_LISTEN__\\n'; { ss -lntup 2>/dev/null || netstat -lntup 2>/dev/null || netstat -an 2>/dev/null | grep -Ei 'listen|udp'; } | head -n 180"
  ].join("\n");
}

function parseNetworkInfo(stdout) {
  const sections = splitMarkedSections(stdout, [
    "HOST",
    "KERNEL",
    "LINKS",
    "ADDRS",
    "ROUTES",
    "DNS",
    "LISTEN"
  ]);
  const interfaces = new Map();
  parseLinks(interfaces, compactLines(sections.LINKS.join("\n"), 180));
  parseLinuxAddresses(interfaces, compactLines(sections.ADDRS.join("\n"), 240));
  const routeInfo = parseRoutes(sections.ROUTES);
  return {
    ok: true,
    host: compactLines(sections.HOST.join("\n"), 2).pop() || "",
    kernel: compactLines(sections.KERNEL.join("\n"), 2).pop() || "",
    interfaces: [...interfaces.values()].slice(0, 60),
    dns: parseDns(sections.DNS),
    routes: routeInfo.routes,
    defaultGateways: routeInfo.defaultGateways,
    listeners: parseListeners(sections.LISTEN)
  };
}

function buildNetworkTestCommand(targetInput) {
  const { host, port } = validateNetworkTarget(targetInput);
  const hostArg = shellSingleQuote(host);
  const lines = [
    "printf '__OD_TEST_HOST__\\n'",
    `printf '%s\\n' ${hostArg}`,
    "printf '__OD_TEST_DNS__\\n'",
    `{ getent ahosts ${hostArg} 2>/dev/null || getent hosts ${hostArg} 2>/dev/null || host ${hostArg} 2>/dev/null || dscacheutil -q host -a name ${hostArg} 2>/dev/null; } | head -n 14`,
    "printf '__OD_TEST_PING__\\n'",
    `if ping -c 2 -W 2 ${hostArg} >/dev/null 2>&1 || ping -c 2 -t 2 ${hostArg} >/dev/null 2>&1 || ping6 -c 2 -W 2 ${hostArg} >/dev/null 2>&1; then printf 'ok\\n'; else printf 'failed\\n'; fi`
  ];
  if (port !== null) {
    lines.push(
      "printf '__OD_TEST_TCP__\\n'",
      `if command -v nc >/dev/null 2>&1 && { nc -z -w 4 ${hostArg} ${port} >/dev/null 2>&1 || nc -z -G 4 ${hostArg} ${port} >/dev/null 2>&1; }; then printf 'ok\\n'; elif command -v python3 >/dev/null 2>&1 && python3 -c 'import socket,sys;s=socket.create_connection((sys.argv[1],int(sys.argv[2])),4);s.close()' ${hostArg} ${port} >/dev/null 2>&1; then printf 'ok\\n'; else printf 'failed\\n'; fi`
    );
  }
  return {
    host,
    port,
    command: lines.join("\n")
  };
}

function parseNetworkTest(stdout, target = {}) {
  const markers = ["TEST_HOST", "TEST_DNS", "TEST_PING"];
  if (target.port !== null && target.port !== undefined) markers.push("TEST_TCP");
  const sections = splitMarkedSections(stdout, markers);
  const dns = compactLines(sections.TEST_DNS.join("\n"), 14);
  const ping = compactLines(sections.TEST_PING.join("\n"), 2).pop();
  const tcp = target.port !== null && target.port !== undefined
    ? compactLines(sections.TEST_TCP.join("\n"), 2).pop()
    : "";
  return {
    ok: true,
    host: compactLines(sections.TEST_HOST.join("\n"), 2).pop() || target.host || "",
    dns,
    ping: ping === "ok",
    tcp: tcp === "ok",
    tcpTested: target.port !== null && target.port !== undefined,
    reachable: ping === "ok" || tcp === "ok"
  };
}

function buildLogsCommand(scopeInput) {
  const scope = ["system", "login", "access"].includes(String(scopeInput))
    ? String(scopeInput)
    : "system";
  if (scope === "access") {
    return [
      "for f in /var/log/nginx/access.log /var/log/apache2/access.log /var/log/httpd/access_log /var/log/caddy/access.log; do",
      "  if [ -r \"$f\" ]; then printf '# %s\\n' \"$f\"; tail -n 240 \"$f\"; fi",
      "done"
    ].join("\n");
  }
  if (scope === "login") {
    return [
      "printf '__OD_LAST__\\n'",
      "{ last -n 80 -F -i 2>/dev/null || last -n 80 -i 2>/dev/null || last -n 80 2>/dev/null; } | head -n 100",
      "printf '__OD_AUTH__\\n'",
      "out=$(journalctl --no-pager -n 260 -o short-iso _COMM=sshd _COMM=sudo _COMM=login _COMM=su 2>/dev/null); if [ -n \"$out\" ]; then printf '%s\\n' \"$out\"; else for f in /var/log/auth.log /var/log/secure; do if [ -r \"$f\" ]; then printf '# %s\\n' \"$f\"; tail -n 240 \"$f\"; fi; done; fi"
    ].join("\n");
  }
  return [
    'out=$(journalctl --no-pager -n 320 -o short-iso 2>/dev/null); if [ -n "$out" ]; then printf "%s\\n" "$out"; else for f in /var/log/syslog /var/log/messages /var/log/kern.log; do if [ -r "$f" ]; then printf "# %s\\n" "$f"; tail -n 240 "$f"; fi; done; fi'
  ].join("\n");
}

function parseLogs(stdout, scopeInput = "system") {
  const scope = ["login", "access"].includes(scopeInput) ? scopeInput : "system";
  if (scope === "access") {
    const lines = compactLines(stdout, 260);
    return {
      ok: true,
      scope,
      sections: [{ key: "access", title: "Web 访问日志", lines }],
      lines
    };
  }
  if (scope === "login") {
    const sections = splitMarkedSections(stdout, ["LAST", "AUTH"]);
    return {
      ok: true,
      scope,
      sections: [
        {
          key: "last",
          title: "登录会话记录",
          lines: compactLines(sections.LAST.join("\n"), 120)
        },
        {
          key: "auth",
          title: "认证与 sudo 日志",
          lines: compactLines(sections.AUTH.join("\n"), 260)
        }
      ],
      lines: [
        ...compactLines(sections.LAST.join("\n"), 120),
        ...compactLines(sections.AUTH.join("\n"), 260)
      ]
    };
  }
  const lines = compactLines(stdout, MAX_LOG_LINES);
  return {
    ok: true,
    scope,
    sections: [{ key: "system", title: "系统日志", lines }],
    lines
  };
}

function buildTimeStatusCommand() {
  return [
    "printf '__OD_EPOCH__\\n'; date +%s 2>/dev/null || true",
    "printf '__OD_LOCAL__\\n'; date '+%Y-%m-%d %H:%M:%S %z %Z' 2>/dev/null || true",
    "printf '__OD_UTC__\\n'; date -u '+%Y-%m-%d %H:%M:%S UTC' 2>/dev/null || true",
    "printf '__OD_TIMEZONE__\\n'; { timedatectl show -p Timezone --value 2>/dev/null || cat /etc/timezone 2>/dev/null || readlink /etc/localtime 2>/dev/null | sed 's#.*/zoneinfo/##'; } | head -n 1",
    "printf '__OD_NTP_SYNC__\\n'; timedatectl show -p NTPSynchronized --value 2>/dev/null || true",
    "printf '__OD_NTP_ENABLED__\\n'; timedatectl show -p NTP --value 2>/dev/null || systemsetup -getusingnetworktime 2>/dev/null || true",
    "printf '__OD_NTP_DAEMONS__\\n'; { systemctl is-active --quiet systemd-timesyncd 2>/dev/null && echo systemd-timesyncd; systemctl is-active --quiet chronyd 2>/dev/null && echo chronyd; systemctl is-active --quiet ntp 2>/dev/null && echo ntp; pgrep -x ntpd >/dev/null 2>&1 && echo ntpd; pgrep -x chronyd >/dev/null 2>&1 && echo chronyd; } | sort -u | head -n 10"
  ].join("\n");
}

function parseBooleanish(value) {
  const normalized = String(value || "").trim().toLowerCase();
  if (["yes", "true", "1", "enabled", "on", "active"].includes(normalized)) return true;
  if (["no", "false", "0", "disabled", "off", "inactive"].includes(normalized)) return false;
  if (normalized.includes("network time: on")) return true;
  if (normalized.includes("network time: off")) return false;
  return null;
}

function parseTimeStatus(stdout) {
  const sections = splitMarkedSections(stdout, [
    "EPOCH",
    "LOCAL",
    "UTC",
    "TIMEZONE",
    "NTP_SYNC",
    "NTP_ENABLED",
    "NTP_DAEMONS"
  ]);
  const first = (key) => compactLines(sections[key].join("\n"), 2).pop() || "";
  const epoch = Number(first("EPOCH"));
  const daemons = compactLines(sections.NTP_DAEMONS.join("\n"), 12);
  const ntpEnabledValue = parseBooleanish(first("NTP_ENABLED"));
  const ntpSynchronized = parseBooleanish(first("NTP_SYNC"));
  return {
    ok: true,
    epoch: Number.isFinite(epoch) && epoch > 0 ? epoch : null,
    localTime: first("LOCAL"),
    utcTime: first("UTC"),
    timezone: first("TIMEZONE"),
    ntpEnabled: ntpEnabledValue === null
      ? (daemons.length ? true : null)
      : ntpEnabledValue,
    ntpSynchronized,
    ntpDaemons: daemons
  };
}

function buildTimeSyncCommand() {
  return [
    "if command -v timedatectl >/dev/null 2>&1; then timedatectl set-ntp true",
    "elif command -v systemsetup >/dev/null 2>&1; then systemsetup -setusingnetworktime on",
    "elif command -v sntp >/dev/null 2>&1; then sntp -sS time.apple.com",
    "else printf 'OrbitDesk: unsupported time synchronization tool\\n' >&2; exit 127; fi"
  ].join("\n");
}

function buildTimezoneCommand(timezoneInput) {
  const timezone = normalizeTimezone(timezoneInput);
  const quoted = shellSingleQuote(timezone);
  return [
    `if command -v timedatectl >/dev/null 2>&1; then timedatectl set-timezone ${quoted}`,
    `elif command -v systemsetup >/dev/null 2>&1; then systemsetup -settimezone ${quoted}`,
    "else printf 'OrbitDesk: unsupported timezone tool\\n' >&2; exit 127; fi"
  ].join("\n");
}

function buildServicesCommand() {
  return [
    "printf '__OD_SYSTEMD__\\n'; command -v systemctl >/dev/null 2>&1 && echo available || echo unavailable",
    "printf '__OD_FAILED__\\n'; if command -v systemctl >/dev/null 2>&1; then systemctl --failed --no-pager --no-legend --plain 2>/dev/null | head -n 80; fi",
    "printf '__OD_RUNNING__\\n'; if command -v systemctl >/dev/null 2>&1; then systemctl list-units --type=service --state=running --no-pager --no-legend --plain 2>/dev/null | head -n 120; fi",
    "printf '__OD_DOCKER__\\n'; if command -v docker >/dev/null 2>&1; then docker ps --format '{{.ID}}\\t{{.Names}}\\t{{.Image}}\\t{{.Status}}\\t{{.Ports}}' 2>&1 | head -n 80; else printf '__OD_NO_DOCKER__\\n'; fi"
  ].join("\n");
}

function parseSystemdLine(line) {
  const cleaned = line.trim().replace(/^●\s*/, "");
  if (!cleaned) return null;
  const tokens = cleaned.split(/\s+/);
  if (tokens.length < 4) return null;
  return {
    unit: tokens[0],
    load: tokens[1],
    active: tokens[2],
    sub: tokens[3],
    description: tokens.slice(4).join(" ")
  };
}

function parseServices(stdout) {
  const sections = splitMarkedSections(stdout, [
    "SYSTEMD",
    "FAILED",
    "RUNNING",
    "DOCKER"
  ]);
  const systemdAvailable = compactLines(sections.SYSTEMD.join("\n"), 2).pop() !== "unavailable";
  const failed = compactLines(sections.FAILED.join("\n"), 80)
    .map(parseSystemdLine)
    .filter(Boolean);
  const running = compactLines(sections.RUNNING.join("\n"), 120)
    .map(parseSystemdLine)
    .filter(Boolean);
  const dockerLines = compactLines(sections.DOCKER.join("\n"), 80);
  const dockerUnavailable = dockerLines.some((line) => line === "__OD_NO_DOCKER__");
  const dockerError = dockerLines.find((line) =>
    /permission denied|cannot connect|daemon|not found|docker\.sock/i.test(line)
  ) || "";
  const containers = dockerUnavailable || dockerError
    ? []
    : dockerLines.map((line) => {
        const fields = line.split("\t");
        if (fields.length < 4) return null;
        return {
          id: fields[0] || "",
          name: fields[1] || fields[0] || "",
          image: fields[2] || "",
          status: fields[3] || "",
          ports: fields[4] || ""
        };
      }).filter(Boolean);
  return {
    ok: true,
    systemdAvailable,
    failed,
    running,
    docker: {
      available: !dockerUnavailable && !dockerError,
      error: dockerError,
      containers
    }
  };
}

function normalizeProcessPid(value) {
  const pid = Number(value);
  if (!Number.isInteger(pid) || pid < 2 || pid > 4194304) {
    throw new Error("进程 PID 无效");
  }
  return pid;
}

function buildProcessInfoCommand(pidInput) {
  const pid = normalizeProcessPid(pidInput);
  return [
    `LC_ALL=C ps -p ${pid} -o pid=,ppid=,user=,stat=,etime=,%cpu=,%mem=,rss=,vsz=,lstart=,args= 2>/dev/null | head -n 2`,
    "printf '\\n__OD_DONE__\\n'"
  ].join("\n");
}

function parseProcessInfo(stdout) {
  const line = stripControl(stdout)
    .split("__OD_DONE__")[0]
    .split("\n")
    .map((item) => item.trim())
    .find(Boolean) || "";
  if (!line) {
    return { ok: false, error: "进程不存在或已退出" };
  }
  const tokens = line.split(/\s+/);
  if (tokens.length < 15) {
    return { ok: false, error: "无法解析进程属性" };
  }
  const rssKiB = Number(tokens[7]);
  const vszKiB = Number(tokens[8]);
  return {
    ok: true,
    pid: Number(tokens[0]),
    ppid: Number(tokens[1]),
    user: tokens[2],
    state: tokens[3],
    elapsed: tokens[4],
    cpu: Number(tokens[5]),
    memory: Number(tokens[6]),
    rssBytes: Number.isFinite(rssKiB) ? rssKiB * 1024 : null,
    vszBytes: Number.isFinite(vszKiB) ? vszKiB * 1024 : null,
    startedAt: tokens.slice(9, 14).join(" "),
    command: tokens.slice(14).join(" ")
  };
}

function buildProcessThreadsCommand(pidInput) {
  const pid = normalizeProcessPid(pidInput);
  return [
    "printf '__OD_THREADS__\\n'",
    `if [ -d /proc/${pid}/task ] && ls /proc/${pid}/task >/dev/null 2>&1; then`,
    `  for t in /proc/${pid}/task/*; do [ -d "$t" ] || continue; tid=$(basename "$t"); comm=$(cat "$t/comm" 2>/dev/null | head -n 1); stat=$(awk '{print $3}' "$t/stat" 2>/dev/null); printf 'THREAD=%s|%s|%s\\n' "$tid" "$stat" "$comm"; done | head -n 200`,
    "else",
    `  ps -T -p ${pid} -o spid=,stat=,comm= 2>/dev/null | head -n 200`,
    "fi"
  ].join("\n");
}

function parseProcessThreads(stdout, pidInput) {
  const pid = normalizeProcessPid(pidInput);
  const raw = stripControl(stdout);
  const marker = raw.lastIndexOf("__OD_THREADS__");
  const body = marker >= 0 ? raw.slice(marker + "__OD_THREADS__".length) : raw;
  const threads = [];
  for (const rawLine of body.split("\n")) {
    const line = rawLine.trim();
    if (!line) continue;
    if (line.startsWith("THREAD=")) {
      const fields = line.slice("THREAD=".length).split("|");
      if (fields.length < 3) continue;
      const tid = Number(fields[0]);
      if (!Number.isInteger(tid) || tid <= 0) continue;
      threads.push({
        tid,
        state: fields[1].trim(),
        command: fields.slice(2).join("|").trim()
      });
    } else {
      const tokens = line.split(/\s+/);
      const tid = Number(tokens[0]);
      if (!Number.isInteger(tid) || tid <= 0) continue;
      threads.push({
        tid,
        state: tokens[1] || "",
        command: tokens.slice(2).join(" ")
      });
    }
    if (threads.length >= 200) break;
  }
  return { ok: true, pid, threads };
}

function buildProcessConnectionsCommand(pidInput) {
  const pid = normalizeProcessPid(pidInput);
  return [
    "printf '__OD_CONNECTIONS__\\n'",
    `if command -v ss >/dev/null 2>&1; then ss -tunp 2>/dev/null | grep -E "pid=${pid}(,|\\))" | head -n 100; elif command -v lsof >/dev/null 2>&1; then lsof -nP -a -p ${pid} -i 2>/dev/null | head -n 100; fi`
  ].join("\n");
}

function parseProcessConnections(stdout, pidInput) {
  const pid = normalizeProcessPid(pidInput);
  const raw = stripControl(stdout);
  const marker = raw.lastIndexOf("__OD_CONNECTIONS__");
  const body = marker >= 0 ? raw.slice(marker + "__OD_CONNECTIONS__".length) : raw;
  const connections = [];
  for (const rawLine of body.split("\n")) {
    const line = rawLine.trim();
    if (!line ||
        /^Netid\b/i.test(line) ||
        /^COMMAND\b/i.test(line) ||
        /^Proto\b/i.test(line)) {
      continue;
    }
    const tokens = line.split(/\s+/);
    const protocolIndex = tokens.findIndex((token) => /^(?:tcp|udp)$/i.test(token));
    if (protocolIndex === 0 && tokens.length >= 6) {
      const protocol = tokens[0].toLowerCase();
      const state = tokens[1] || "";
      const local = tokens[4] || "";
      const remote = tokens[5] || "";
      const processMatch = line.match(/users:\(\("([^"]+)"/);
      connections.push({
        protocol,
        state,
        local,
        remote,
        process: processMatch ? processMatch[1] : ""
      });
    } else if (protocolIndex > 0) {
      const protocol = tokens[protocolIndex].toLowerCase();
      const endpoint = tokens[protocolIndex + 1] || "";
      const [local, remote] = endpoint.split("->");
      const stateMatch = line.match(/\(([^)]+)\)\s*$/);
      connections.push({
        protocol,
        state: stateMatch ? stateMatch[1] : "",
        local: local || "",
        remote: remote || "",
        process: tokens[0] || ""
      });
    }
    if (connections.length >= 100) break;
  }
  return { ok: true, pid, connections };
}

function parseHumanBytes(value) {
  const match = String(value || "").trim().match(/^([0-9]+(?:\.[0-9]+)?)\s*([KMGTP]?i?B|B|M|G|T)?$/i);
  if (!match) return null;
  const amount = Number(match[1]);
  const unit = String(match[2] || "B").toUpperCase();
  const multipliers = {
    B: 1,
    KB: 1024,
    KIB: 1024,
    MB: 1024 ** 2,
    MIB: 1024 ** 2,
    M: 1024 ** 2,
    GB: 1024 ** 3,
    GIB: 1024 ** 3,
    G: 1024 ** 3,
    TB: 1024 ** 4,
    TIB: 1024 ** 4,
    T: 1024 ** 4
  };
  if (!Number.isFinite(amount)) return null;
  return Math.round(amount * (multipliers[unit] || 1));
}

function parseLoadAverage(text) {
  const raw = String(text || "");
  const proc = raw.match(/^\s*([0-9]+(?:\.[0-9]+)?)\s+([0-9]+(?:\.[0-9]+)?)\s+([0-9]+(?:\.[0-9]+)?)/m);
  if (proc) {
    return {
      one: Number(proc[1]),
      five: Number(proc[2]),
      fifteen: Number(proc[3])
    };
  }
  const uptime = raw.match(/load averages?\s*:\s*([0-9.]+)[,\s]+([0-9.]+)[,\s]+([0-9.]+)/i);
  const mac = raw.match(/\{\s*([0-9.]+)\s+([0-9.]+)\s+([0-9.]+)\s*\}/);
  const match = uptime || mac;
  if (!match) return { one: null, five: null, fifteen: null };
  return {
    one: Number(match[1]),
    five: Number(match[2]),
    fifteen: Number(match[3])
  };
}

function parseMemoryInfo(text) {
  const raw = String(text || "");
  const readKiB = (key) => {
    const match = raw.match(new RegExp(`^${key}:\\s*(\\d+)\\s*kB`, "mi"));
    return match ? Number(match[1]) * 1024 : null;
  };
  let totalBytes = readKiB("MemTotal");
  const availableKiB = readKiB("MemAvailable");
  const freeKiB = readKiB("MemFree");
  const buffersKiB = readKiB("Buffers");
  const cachedKiB = readKiB("Cached");
  let availableBytes = availableKiB !== null
    ? availableKiB
    : freeKiB !== null
      ? (freeKiB + (buffersKiB || 0) + (cachedKiB || 0))
      : null;
  if (totalBytes === null) {
    const macTotal = raw.match(/^\s*(\d{6,})\s*$/m);
    if (macTotal) totalBytes = Number(macTotal[1]);
  }
  if (availableBytes === null) {
    const pageSizeMatch = raw.match(/page size of\s+(\d+)\s+bytes/i);
    const pageSize = pageSizeMatch ? Number(pageSizeMatch[1]) : 4096;
    const pages = (key) => {
      const match = raw.match(new RegExp(`^${key}:\\s*(\\d+)\\.`, "mi"));
      return match ? Number(match[1]) : 0;
    };
    const free = pages("Pages free");
    const inactive = pages("Pages inactive");
    const speculative = pages("Pages speculative");
    if (free + inactive + speculative > 0) {
      availableBytes = (free + inactive + speculative) * pageSize;
    }
  }
  if (totalBytes === null) totalBytes = 0;
  if (availableBytes === null) availableBytes = 0;
  availableBytes = Math.min(totalBytes || availableBytes, Math.max(0, availableBytes));
  return {
    totalBytes,
    availableBytes,
    usedBytes: Math.max(0, totalBytes - availableBytes)
  };
}

function parseSwapInfo(text) {
  const raw = String(text || "");
  const devices = [];
  for (const line of raw.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed || /^Filename\s+/i.test(trimmed)) continue;
    const tokens = trimmed.split(/\s+/);
    if (tokens.length < 5) continue;
    const sizeKiB = Number(tokens[2]);
    const usedKiB = Number(tokens[3]);
    if (!Number.isFinite(sizeKiB) || !Number.isFinite(usedKiB)) continue;
    devices.push({
      name: tokens[0],
      type: tokens[1],
      sizeBytes: Math.max(0, Math.round(sizeKiB * 1024)),
      usedBytes: Math.max(0, Math.round(usedKiB * 1024))
    });
  }
  if (devices.length) {
    const totalBytes = devices.reduce((sum, item) => sum + item.sizeBytes, 0);
    const usedBytes = devices.reduce((sum, item) => sum + item.usedBytes, 0);
    return {
      totalBytes,
      usedBytes,
      freeBytes: Math.max(0, totalBytes - usedBytes),
      devices
    };
  }
  const mac = raw.match(/total\s*=\s*([0-9.]+\s*[KMGT]?)\s+used\s*=\s*([0-9.]+\s*[KMGT]?)\s+free\s*=\s*([0-9.]+\s*[KMGT]?)/i);
  if (mac) {
    const totalBytes = parseHumanBytes(mac[1]) || 0;
    const usedBytes = parseHumanBytes(mac[2]) || 0;
    const freeBytes = parseHumanBytes(mac[3]) || Math.max(0, totalBytes - usedBytes);
    return { totalBytes, usedBytes, freeBytes, devices: [] };
  }
  return { totalBytes: 0, usedBytes: 0, freeBytes: 0, devices: [] };
}

function parseGpuInfo(text) {
  const gpus = [];
  const seen = new Set();
  let current = null;
  const push = (gpu) => {
    const name = String(gpu?.name || "").trim();
    if (!name || seen.has(name)) return null;
    seen.add(name);
    const entry = {
      name,
      memoryTotalBytes: Math.max(0, Number(gpu.memoryTotalBytes) || 0),
      memoryUsedBytes: Math.max(0, Number(gpu.memoryUsedBytes) || 0),
      driver: String(gpu.driver || "").trim(),
      temperatureC: Number.isFinite(Number(gpu.temperatureC)) && gpu.temperatureC !== null
        ? Number(gpu.temperatureC)
        : null,
      fanPercent: Number.isFinite(Number(gpu.fanPercent)) && gpu.fanPercent !== null
        ? Number(gpu.fanPercent)
        : null
    };
    gpus.push(entry);
    return entry;
  };
  for (const rawLine of String(text || "").split("\n")) {
    const line = rawLine.trim();
    if (!line) continue;
    const nvidia = line.split(",").map((item) => item.trim());
    if (nvidia.length >= 4 &&
        Number.isFinite(Number(nvidia[1])) &&
        Number.isFinite(Number(nvidia[2]))) {
      push({
        name: nvidia[0],
        memoryTotalBytes: Number(nvidia[1]) * 1024 * 1024,
        memoryUsedBytes: Number(nvidia[2]) * 1024 * 1024,
        driver: nvidia[3],
        temperatureC: nvidia[4] === undefined || nvidia[4] === "" ? null : Number(nvidia[4]),
        fanPercent: nvidia[5] === undefined || nvidia[5] === "" ? null : Number(nvidia[5])
      });
      continue;
    }
    const chipset = line.match(/^Chipset Model:\s*(.+)$/i);
    if (chipset) {
      current = push({ name: chipset[1], memoryTotalBytes: 0, memoryUsedBytes: 0, driver: "" });
      continue;
    }
    const vram = line.match(/^VRAM \(Total\):\s*(.+)$/i);
    if (vram) {
      if (!current) {
        current = push({ name: "GPU", memoryTotalBytes: 0, memoryUsedBytes: 0, driver: "" });
      }
      if (current) current.memoryTotalBytes = parseHumanBytes(vram[1]) || 0;
      continue;
    }
    const metal = line.match(/^Metal Support:\s*(.+)$/i);
    if (metal && current) {
      current.driver = metal[1];
      continue;
    }
    if (/\b(?:VGA compatible controller|3D controller|Display controller)\b/i.test(line)) {
      const name = line.replace(/^.*?controller:\s*/i, "").trim();
      push({ name, memoryTotalBytes: 0, memoryUsedBytes: 0, driver: "" });
    }
  }
  return gpus.slice(0, 8);
}

function buildOverviewCommand() {
  return [
    "printf '__OD_HOST__\\n'; hostname 2>/dev/null || uname -n 2>/dev/null || true",
    "printf '__OD_KERNEL__\\n'; uname -srm 2>/dev/null || true",
    "printf '__OD_ARCH__\\n'; uname -m 2>/dev/null || true",
    "printf '__OD_CORES__\\n'; nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || true",
    "printf '__OD_LOAD__\\n'; cat /proc/loadavg 2>/dev/null || uptime 2>/dev/null || true",
    "printf '__OD_MEM__\\n'; { cat /proc/meminfo 2>/dev/null | head -n 40; sysctl -n hw.memsize 2>/dev/null; vm_stat 2>/dev/null | head -n 20; } | head -n 60",
    "printf '__OD_SWAP__\\n'; { cat /proc/swaps 2>/dev/null; sysctl -n vm.swapusage 2>/dev/null; } | head -n 40",
    "printf '__OD_CPU__\\n'; { grep -m1 -E 'model name|Hardware|Processor' /proc/cpuinfo 2>/dev/null; sysctl -n machdep.cpu.brand_string 2>/dev/null; } | head -n 4",
    "printf '__OD_GPU__\\n'; { if command -v nvidia-smi >/dev/null 2>&1; then nvidia-smi --query-gpu=name,memory.total,memory.used,driver_version,temperature.gpu,fan.speed --format=csv,noheader,nounits 2>/dev/null | head -n 8; fi; if command -v lspci >/dev/null 2>&1; then lspci 2>/dev/null | grep -Ei 'vga|3d|display' | head -n 8; fi; if command -v system_profiler >/dev/null 2>&1; then system_profiler SPDisplaysDataType 2>/dev/null | grep -E 'Chipset Model|VRAM|Metal|Vendor' | head -n 16; fi; } | head -n 24"
  ].join("\n");
}

function parseOverview(stdout) {
  const sections = splitMarkedSections(stdout, [
    "HOST",
    "KERNEL",
    "ARCH",
    "CORES",
    "LOAD",
    "MEM",
    "SWAP",
    "CPU",
    "GPU"
  ]);
  const first = (key) => compactLines(sections[key].join("\n"), 2).pop() || "";
  const cpuLine = compactLines(sections.CPU.join("\n"), 4)[0] || "";
  const cpuModel = cpuLine
    .replace(/^(?:model name|Hardware|Processor)\s*:\s*/i, "")
    .trim();
  const memory = parseMemoryInfo(sections.MEM.join("\n"));
  const swap = parseSwapInfo(sections.SWAP.join("\n"));
  const cores = Math.max(0, Math.round(Number(first("CORES")) || 0));
  const host = first("HOST");
  const kernel = first("KERNEL");
  const architecture = first("ARCH");
  return {
    ok: true,
    host,
    kernel,
    architecture,
    cpuModel,
    cores,
    load: parseLoadAverage(sections.LOAD.join("\n")),
    memory,
    swap: {
      totalBytes: swap.totalBytes,
      usedBytes: swap.usedBytes,
      freeBytes: swap.freeBytes
    },
    gpu: parseGpuInfo(sections.GPU.join("\n")),
    hardware: {
      host,
      kernel,
      architecture,
      cpuModel,
      cores,
      memoryTotalBytes: memory.totalBytes
    }
  };
}

function backupListShell() {
  return "if [ -d /var/lib/orbitdesk/backups ]; then for f in /var/lib/orbitdesk/backups/*.bak; do [ -f \"$f\" ] || continue; id=$(basename \"$f\"); size=$(wc -c < \"$f\" 2>/dev/null | tr -d ' '); mtime=$(stat -c %Y \"$f\" 2>/dev/null || stat -f %m \"$f\" 2>/dev/null || echo 0); target=''; reload=''; if [ -f \"$f.meta\" ]; then target=$(sed -n '1p' \"$f.meta\" 2>/dev/null); reload=$(sed -n '2p' \"$f.meta\" 2>/dev/null); fi; printf 'BACKUP_ITEM=%s|%s|%s|%s|%s\\n' \"$id\" \"$size\" \"$mtime\" \"$target\" \"$reload\"; done | sort -t'|' -k3 -nr | head -n 40; fi";
}

function buildStorageCommand() {
  return [
    "printf '__OD_DF__\\n'; df -Pk 2>/dev/null | head -n 120",
    "printf '__OD_INODES__\\n'; df -Pi 2>/dev/null | head -n 120",
    "printf '__OD_MOUNTS__\\n'; { cat /proc/mounts 2>/dev/null || mount 2>/dev/null; } | head -n 180",
    "printf '__OD_SWAP__\\n'; { cat /proc/swaps 2>/dev/null; sysctl -n vm.swapusage 2>/dev/null; } | head -n 40",
    `printf '__OD_BACKUPS__\\n'; ${backupListShell()}`
  ].join("\n");
}

const PSEUDO_FILESYSTEMS = new Set([
  "proc", "sysfs", "devtmpfs", "devpts", "securityfs", "debugfs", "tracefs",
  "pstore", "mqueue", "hugetlbfs", "fusectl", "configfs", "autofs",
  "binfmt_misc", "cgroup", "cgroup2", "rpc_pipefs", "nfsd", "nsfs"
]);

function isPseudoMount(mountpoint) {
  const value = String(mountpoint || "");
  return value === "/proc" || value.startsWith("/proc/") ||
    value === "/sys" || value.startsWith("/sys/") ||
    value === "/dev" || value.startsWith("/dev/") ||
    value === "/run" || (value.startsWith("/run/") && !value.startsWith("/run/media/")) ||
    value === "/snap" || value.startsWith("/snap/") ||
    /^\/System\/Volumes\/(?:Preboot|VM|Update|Recovery|Hardware)(?:\/|$)/.test(value);
}

function parseDfOutput(lines) {
  const mounts = [];
  for (const line of lines) {
    const match = line.match(/^(\S+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)%\s+(.+)$/);
    if (!match) continue;
    const mountpoint = match[6].trim();
    if (isPseudoMount(mountpoint)) continue;
    const totalBytes = Number(match[2]) * 1024;
    const usedBytes = Number(match[3]) * 1024;
    const availableBytes = Number(match[4]) * 1024;
    const usePercent = Math.min(100, Math.max(0, Number(match[5])));
    if (!Number.isFinite(totalBytes) || totalBytes <= 0) continue;
    mounts.push({
      device: match[1],
      fstype: "",
      mountpoint,
      totalBytes,
      usedBytes,
      availableBytes,
      usePercent
    });
  }
  return mounts;
}

function parseInodeOutput(lines) {
  const map = new Map();
  for (const line of lines) {
    const mac = line.match(/^(\S+)\s+\d+\s+\d+\s+\d+\s+\d+%\s+(\d+)\s+(\d+)\s+(\d+)%\s+(.+)$/);
    if (mac) {
      const inodeUsed = Number(mac[2]);
      const inodeAvailable = Number(mac[3]);
      map.set(mac[5].trim(), {
        inodeTotal: inodeUsed + inodeAvailable,
        inodeUsed,
        inodeAvailable,
        inodeUsePercent: Math.min(100, Math.max(0, Number(mac[4])))
      });
      continue;
    }
    const match = line.match(/^(\S+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)%\s+(.+)$/);
    if (!match) continue;
    map.set(match[6].trim(), {
      inodeTotal: Number(match[2]),
      inodeUsed: Number(match[3]),
      inodeAvailable: Number(match[4]),
      inodeUsePercent: Math.min(100, Math.max(0, Number(match[5])))
    });
  }
  return map;
}

function parseMountOptions(lines) {
  const map = new Map();
  for (const line of lines) {
    const mac = line.match(/^(.+?)\s+on\s+(.+?)\s+\((.+)\)$/);
    if (mac) {
      const options = mac[3].split(",").map((item) => item.trim().toLowerCase());
      map.set(mac[2], {
        fstype: options[0] || "",
        readOnly: options.includes("read-only") || options.includes("ro")
      });
      continue;
    }
    const linux = line.trim().split(/\s+/);
    if (linux.length >= 4 && linux[0].startsWith("/")) {
      const options = linux[3].split(",");
      map.set(linux[1], {
        fstype: linux[2].toLowerCase(),
        readOnly: options.includes("ro")
      });
    }
  }
  return map;
}

function parseBackupItems(lines) {
  const backups = [];
  for (const line of lines) {
    if (!line.startsWith("BACKUP_ITEM=")) continue;
    const parts = line.slice("BACKUP_ITEM=".length).split("|");
    if (parts.length < 5) continue;
    const [id, sizeRaw, mtimeRaw, target, reload] = parts;
    if (!/^(?:network|fstab)-[A-Za-z0-9_.-]{1,180}\.bak$/.test(id) || id.includes("..")) continue;
    const network = id.match(/^network-(netplan|systemd-networkd|networkmanager)-(.+?)-\d{14}-[0-9a-f]{6}\.bak$/);
    backups.push({
      id,
      size: Math.max(0, Number(sizeRaw) || 0),
      createdAt: Math.max(0, Number(mtimeRaw) || 0) * 1000,
      path: target || "",
      reload: reload || "",
      backend: network ? network[1] : "storage",
      interfaceName: network ? network[2] : ""
    });
  }
  return backups;
}

function parseStorage(stdout) {
  const sections = splitMarkedSections(stdout, [
    "DF",
    "INODES",
    "MOUNTS",
    "SWAP",
    "BACKUPS"
  ]);
  const dfRows = parseDfOutput(compactLines(sections.DF.join("\n"), 120));
  const inodeMap = parseInodeOutput(compactLines(sections.INODES.join("\n"), 120));
  const mountMap = parseMountOptions(compactLines(sections.MOUNTS.join("\n"), 180));
  const mounts = dfRows
    .map((row) => {
      const mountInfo = mountMap.get(row.mountpoint) || {};
      return {
        ...row,
        fstype: mountInfo.fstype || row.fstype || "unknown",
        readOnly: Boolean(mountInfo.readOnly),
        inodeTotal: inodeMap.get(row.mountpoint)?.inodeTotal ?? null,
        inodeUsed: inodeMap.get(row.mountpoint)?.inodeUsed ?? null,
        inodeAvailable: inodeMap.get(row.mountpoint)?.inodeAvailable ?? null,
        inodeUsePercent: inodeMap.get(row.mountpoint)?.inodeUsePercent ?? null
      };
    })
    .filter((row) => !PSEUDO_FILESYSTEMS.has(row.fstype));
  const swap = parseSwapInfo(sections.SWAP.join("\n"));
  return {
    ok: true,
    mounts,
    swap: {
      totalBytes: swap.totalBytes,
      usedBytes: swap.usedBytes,
      freeBytes: swap.freeBytes
    },
    swapDevices: swap.devices,
    backups: parseBackupItems(compactLines(sections.BACKUPS.join("\n"), 60))
      .filter((item) => item.id.startsWith("fstab-"))
  };
}

function buildBlockDevicesCommand() {
  return [
    "printf '__OD_LSBLK__\\n'",
    "if command -v lsblk >/dev/null 2>&1; then",
    "  lsblk -b -P -o NAME,TYPE,FSTYPE,SIZE,MOUNTPOINT 2>/dev/null | head -n 200",
    "fi"
  ].join("\n");
}

function unescapeLsblkValue(value) {
  return String(value ?? "")
    .replace(/\\x([0-9a-fA-F]{2})/g, (_match, hex) =>
      String.fromCharCode(Number.parseInt(hex, 16))
    )
    .replace(/\\"/g, "\"")
    .replace(/\\\\/g, "\\");
}

function parseBlockDevices(stdout) {
  const raw = stripControl(stdout);
  const marker = raw.lastIndexOf("__OD_LSBLK__");
  const body = marker >= 0
    ? raw.slice(marker + "__OD_LSBLK__".length)
    : raw;
  const devices = [];
  for (const rawLine of body.split("\n")) {
    const line = rawLine.trim();
    if (!line || !/\bNAME=/.test(line)) continue;
    const fields = {};
    const pattern = /([A-Z0-9_-]+)="((?:[^"\\]|\\.)*)"/g;
    let match;
    while ((match = pattern.exec(line)) !== null) {
      fields[match[1]] = unescapeLsblkValue(match[2]);
    }
    const name = String(fields.NAME || "").trim().slice(0, 120);
    if (!name) continue;
    const type = String(fields.TYPE || "unknown").trim().toLowerCase().slice(0, 32);
    const fstype = String(fields.FSTYPE || "").trim().toLowerCase().slice(0, 64);
    const sizeValue = Number(fields.SIZE);
    const sizeBytes = Number.isFinite(sizeValue) && sizeValue >= 0
      ? Math.min(Math.round(sizeValue), Number.MAX_SAFE_INTEGER)
      : 0;
    const mountpoint = String(fields.MOUNTPOINT || "").trim().slice(0, 512);
    devices.push({
      name,
      type,
      fstype,
      sizeBytes,
      mountpoint,
      isLvm: type === "lvm" || /lvm2|^lvm$/.test(fstype),
      isEncrypted: type === "crypt" || /crypto_luks|luks|bitlocker/.test(fstype)
    });
    if (devices.length >= 200) break;
  }
  return {
    ok: true,
    devices,
    counts: {
      total: devices.length,
      lvm: devices.filter((item) => item.isLvm).length,
      encrypted: devices.filter((item) => item.isEncrypted).length
    }
  };
}

const LVM_NAME_PATTERN = /^[A-Za-z0-9][A-Za-z0-9_.+-]{0,63}$/;
const LVM_DEVICE_PATTERN = /^\/dev(?:\/[A-Za-z0-9._+:-]+)+$/;
const LVM_MAX_DEVICES = 8;
const LVM_MAX_SIZE_MIB = 16777216;
const LVM_FORBIDDEN_DEVICES = new Set([
  "/dev/null",
  "/dev/zero",
  "/dev/full",
  "/dev/random",
  "/dev/urandom",
  "/dev/tty",
  "/dev/ptmx",
  "/dev/console",
  "/dev/mapper/control",
  "/dev/fd",
  "/dev/stdin",
  "/dev/stdout",
  "/dev/stderr"
]);
const LVM_ACTION_ALIASES = Object.freeze({
  pvcreate: "pvCreate",
  vgcreate: "vgCreate",
  lvcreate: "lvCreate",
  lvextend: "lvExtend",
  lvremove: "lvRemove",
  vgremove: "vgRemove",
  pvremove: "pvRemove",
  luksformat: "luksFormat",
  luksopen: "luksOpen",
  luksclose: "luksClose"
});

function cleanLvmText(value, limit = 256) {
  return stripControl(value)
    .replace(/[\u0001-\u001f\u007f]/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, limit);
}

function normalizeLvmDevice(value) {
  const raw = String(value ?? "").trim();
  if (!raw ||
      raw.length > 256 ||
      /[\s\u0000-\u001f\u007f]/.test(raw) ||
      raw.includes("..") ||
      raw.includes("//") ||
      !LVM_DEVICE_PATTERN.test(raw) ||
      LVM_FORBIDDEN_DEVICES.has(raw) ||
      raw.split("/").slice(2).some((segment) =>
        !segment || segment === "." || segment === ".." || segment.startsWith("-")
      )) {
    throw new Error("LVM/LUKS 设备路径无效");
  }
  return raw;
}

function normalizeLvmName(value, label = "卷名") {
  const name = String(value ?? "").trim();
  if (!name || name.length > 64 || !LVM_NAME_PATTERN.test(name)) {
    throw new Error(`${label}必须以字母或数字开头，仅含字母、数字、点、下划线、加号和连字符`);
  }
  return name;
}

function normalizeLvmSizeMiB(value, label = "容量") {
  const numeric = typeof value === "string" ? value.trim() : value;
  const size = numeric === "" || numeric === null || numeric === undefined
    ? Number.NaN
    : Number(numeric);
  if (!Number.isInteger(size) || size < 64 || size > LVM_MAX_SIZE_MIB) {
    throw new Error(`${label}必须是 64–${LVM_MAX_SIZE_MIB} 的整数 MiB`);
  }
  return size;
}

function normalizeLuksPassphrase(value) {
  if (typeof value !== "string" ||
      value.length < 8 ||
      value.length > 1024 ||
      /[\u0000\r\n]/.test(value)) {
    throw new Error("LUKS 口令必须为 8–1024 个字符且不能包含换行或空字符");
  }
  return value;
}

function normalizeLvmDeviceList(value) {
  const list = Array.isArray(value)
    ? value
    : String(value ?? "").split(/[\s,]+/).filter(Boolean);
  const devices = [];
  const seen = new Set();
  for (const item of list) {
    const device = normalizeLvmDevice(item);
    if (seen.has(device)) continue;
    seen.add(device);
    devices.push(device);
  }
  if (!devices.length || devices.length > LVM_MAX_DEVICES) {
    throw new Error(`设备列表必须包含 1–${LVM_MAX_DEVICES} 个不重复设备`);
  }
  return devices;
}

function normalizeLvmActionRequest(body = {}) {
  if (!body || typeof body !== "object" || Array.isArray(body)) {
    throw new Error("LVM/LUKS 操作参数无效");
  }
  const actionKey = String(body.action ?? "")
    .trim()
    .replace(/[-_\s]/g, "")
    .toLowerCase();
  const action = LVM_ACTION_ALIASES[actionKey];
  if (!action) throw new Error("不支持的 LVM/LUKS 操作");
  if (action === "pvCreate") {
    return { action, device: normalizeLvmDevice(body.device) };
  }
  if (action === "vgCreate") {
    return {
      action,
      name: normalizeLvmName(body.name ?? body.vg, "卷组名"),
      devices: normalizeLvmDeviceList(body.devices)
    };
  }
  if (action === "lvCreate") {
    return {
      action,
      vg: normalizeLvmName(body.vg ?? body.vgName, "卷组名"),
      lv: normalizeLvmName(body.lv ?? body.lvName ?? body.name, "逻辑卷名"),
      sizeMiB: normalizeLvmSizeMiB(body.sizeMiB ?? body.size, "逻辑卷容量")
    };
  }
  if (action === "lvExtend") {
    if (body.resizeFilesystem !== undefined &&
        typeof body.resizeFilesystem !== "boolean") {
      throw new Error("resizeFilesystem 必须是布尔值");
    }
    return {
      action,
      vg: normalizeLvmName(body.vg ?? body.vgName, "卷组名"),
      lv: normalizeLvmName(body.lv ?? body.lvName ?? body.name, "逻辑卷名"),
      sizeMiB: normalizeLvmSizeMiB(body.sizeMiB ?? body.size, "增加容量"),
      resizeFilesystem: body.resizeFilesystem === true
    };
  }
  if (action === "lvRemove") {
    return {
      action,
      vg: normalizeLvmName(body.vg ?? body.vgName, "卷组名"),
      lv: normalizeLvmName(body.lv ?? body.lvName ?? body.name, "逻辑卷名")
    };
  }
  if (action === "vgRemove") {
    return {
      action,
      name: normalizeLvmName(body.name ?? body.vg ?? body.vgName, "卷组名")
    };
  }
  if (action === "pvRemove") {
    return { action, device: normalizeLvmDevice(body.device) };
  }
  if (action === "luksFormat") {
    return {
      action,
      device: normalizeLvmDevice(body.device),
      passphrase: normalizeLuksPassphrase(body.passphrase)
    };
  }
  if (action === "luksOpen") {
    return {
      action,
      device: normalizeLvmDevice(body.device),
      mappingName: normalizeLvmName(
        body.mappingName ?? body.name ?? body.mapping,
        "映射名"
      ),
      passphrase: normalizeLuksPassphrase(body.passphrase)
    };
  }
  return {
    action,
    mappingName: normalizeLvmName(
      body.mappingName ?? body.name ?? body.mapping,
      "映射名"
    )
  };
}

function buildLvmInventoryCommand() {
  return [
    "printf '__OD_LVM_TOOLS__\\n'",
    "for tool in pvs vgs lvs cryptsetup blockdev lsblk swapon findmnt; do",
    "  if command -v \"$tool\" >/dev/null 2>&1; then printf '%s=1\\n' \"$tool\"; else printf '%s=0\\n' \"$tool\"; fi",
    "done",
    "printf '__OD_LVM_PVS__\\n'",
    "if command -v pvs >/dev/null 2>&1; then LC_ALL=C pvs --noheadings --units b --nosuffix --separator '|' -o pv_name,vg_name,pv_size,pv_free,pv_attr 2>/dev/null | head -n 200; fi",
    "printf '__OD_LVM_VGS__\\n'",
    "if command -v vgs >/dev/null 2>&1; then LC_ALL=C vgs --noheadings --units b --nosuffix --separator '|' -o vg_name,pv_count,lv_count,vg_size,vg_free,vg_attr 2>/dev/null | head -n 200; fi",
    "printf '__OD_LVM_LVS__\\n'",
    "if command -v lvs >/dev/null 2>&1; then LC_ALL=C lvs --noheadings --units b --nosuffix --separator '|' -o lv_name,vg_name,lv_path,lv_size,data_percent,lv_attr 2>/dev/null | head -n 200; fi",
    "printf '__OD_LVM_BLOCKS__\\n'",
    "if command -v lsblk >/dev/null 2>&1; then LC_ALL=C lsblk -b -P -o NAME,KNAME,PKNAME,TYPE,FSTYPE,SIZE,MOUNTPOINT 2>/dev/null | head -n 240; fi"
  ].join("\n");
}

function parseLvmNumber(value) {
  const numeric = Number(String(value ?? "").trim());
  return Number.isFinite(numeric) && numeric >= 0
    ? Math.min(Math.round(numeric), Number.MAX_SAFE_INTEGER)
    : 0;
}

function parseLsblkFields(line) {
  const fields = {};
  const pattern = /([A-Z0-9_-]+)="((?:[^"\\]|\\.)*)"/g;
  let match;
  while ((match = pattern.exec(line)) !== null) {
    fields[match[1]] = unescapeLsblkValue(match[2]);
  }
  return fields;
}

function parsedLvmDevice(value) {
  try {
    return normalizeLvmDevice(cleanLvmText(value, 256));
  } catch {
    return "";
  }
}

function parsedLvmName(value, label) {
  try {
    return normalizeLvmName(cleanLvmText(value, 64), label);
  } catch {
    return "";
  }
}

function parseLvmInventory(stdout) {
  const sections = splitMarkedSections(stdout, [
    "LVM_TOOLS",
    "LVM_PVS",
    "LVM_VGS",
    "LVM_LVS",
    "LVM_BLOCKS"
  ]);
  const toolNames = ["pvs", "vgs", "lvs", "cryptsetup", "blockdev", "lsblk", "swapon", "findmnt"];
  const availableTools = Object.fromEntries(toolNames.map((name) => [name, false]));
  for (const line of sections.LVM_TOOLS.slice(0, 32)) {
    const match = line.trim().match(/^([a-z]+)=([01])$/);
    if (match && Object.prototype.hasOwnProperty.call(availableTools, match[1])) {
      availableTools[match[1]] = match[2] === "1";
    }
  }
  const pvs = [];
  for (const line of sections.LVM_PVS.slice(0, 200)) {
    const parts = line.split("|");
    if (parts.length < 5) continue;
    const device = parsedLvmDevice(parts[0]);
    if (!device) continue;
    pvs.push({
      device,
      vg: cleanLvmText(parts[1], 64),
      sizeBytes: parseLvmNumber(parts[2]),
      freeBytes: parseLvmNumber(parts[3]),
      attr: cleanLvmText(parts[4], 32)
    });
  }
  const vgs = [];
  for (const line of sections.LVM_VGS.slice(0, 200)) {
    const parts = line.split("|");
    if (parts.length < 6) continue;
    const name = parsedLvmName(parts[0], "卷组名");
    if (!name) continue;
    vgs.push({
      name,
      pvCount: parseLvmNumber(parts[1]),
      lvCount: parseLvmNumber(parts[2]),
      sizeBytes: parseLvmNumber(parts[3]),
      freeBytes: parseLvmNumber(parts[4]),
      attr: cleanLvmText(parts[5], 32)
    });
  }
  const lvs = [];
  for (const line of sections.LVM_LVS.slice(0, 200)) {
    const parts = line.split("|");
    if (parts.length < 6) continue;
    const vg = parsedLvmName(parts[1], "卷组名");
    const name = parsedLvmName(parts[0], "逻辑卷名");
    if (!name || !vg) continue;
    const rawPercent = String(parts[4] ?? "").trim();
    lvs.push({
      name,
      vg,
      path: parsedLvmDevice(parts[2]) ||
        `/dev/${vg}/${name}`,
      sizeBytes: parseLvmNumber(parts[3]),
      dataPercent: rawPercent && Number.isFinite(Number(rawPercent))
        ? Number(rawPercent)
        : null,
      attr: cleanLvmText(parts[5], 32)
    });
  }
  const mounts = [];
  const luks = [];
  for (const rawLine of sections.LVM_BLOCKS.slice(0, 240)) {
    const line = rawLine.trim();
    if (!line || !/\bNAME=/.test(line)) continue;
    const fields = parseLsblkFields(line);
    const name = cleanLvmText(fields.NAME, 120);
    if (!name) continue;
    const kname = cleanLvmText(fields.KNAME || fields.NAME, 160);
    const type = cleanLvmText(fields.TYPE, 32).toLowerCase();
    const fstype = cleanLvmText(fields.FSTYPE, 64).toLowerCase();
    const mountpoint = cleanLvmText(fields.MOUNTPOINT, 512);
    const sizeBytes = parseLvmNumber(fields.SIZE);
    if (mountpoint) {
      mounts.push({
        name,
        path: `/dev/${kname}`,
        mountpoint
      });
    }
    if (fstype === "crypto_luks" || fstype.startsWith("crypto_luks")) {
      luks.push({
        kind: "device",
        name,
        path: `/dev/${kname}`,
        parent: cleanLvmText(fields.PKNAME, 120),
        sizeBytes,
        fstype,
        mountpoints: mountpoint ? [mountpoint] : []
      });
    } else if (type === "crypt") {
      luks.push({
        kind: "mapping",
        name,
        path: `/dev/mapper/${name}`,
        parent: cleanLvmText(fields.PKNAME, 120),
        sizeBytes,
        fstype,
        mountpoints: mountpoint ? [mountpoint] : []
      });
    }
  }
  if (!pvs.length || !vgs.length || !lvs.length) {
    const fallbackDevices = sections.LVM_BLOCKS.slice(0, 240)
      .map(parseLsblkFields)
      .filter((fields) => fields.NAME);
    if (!pvs.length && !availableTools.pvs) {
      for (const fields of fallbackDevices) {
        if (!/lvm2_member|^lvm/i.test(String(fields.FSTYPE || ""))) continue;
        const kname = cleanLvmText(fields.KNAME || fields.NAME, 160);
        if (!kname) continue;
        pvs.push({
          device: `/dev/${kname}`,
          vg: "",
          sizeBytes: parseLvmNumber(fields.SIZE),
          freeBytes: 0,
          attr: "lsblk"
        });
      }
    }
    if (!lvs.length && !availableTools.lvs) {
      for (const fields of fallbackDevices) {
        if (String(fields.TYPE || "").toLowerCase() !== "lvm") continue;
        const name = cleanLvmText(fields.NAME, 120);
        if (!name) continue;
        lvs.push({
          name,
          vg: "",
          path: `/dev/mapper/${name}`,
          sizeBytes: parseLvmNumber(fields.SIZE),
          dataPercent: null,
          attr: "lsblk"
        });
      }
    }
  }
  const warnings = [];
  if (!availableTools.pvs || !availableTools.vgs || !availableTools.lvs) {
    warnings.push("LVM 命令行工具不完整，已使用 lsblk 只读兜底");
  }
  if (!availableTools.cryptsetup) {
    warnings.push("远端缺少 cryptsetup，LUKS 写入操作不可用");
  }
  return {
    ok: true,
    availableTools,
    pvs: pvs.slice(0, 200),
    vgs: vgs.slice(0, 200),
    lvs: lvs.slice(0, 200),
    luks: luks.slice(0, 200),
    mounts: mounts.slice(0, 240),
    warnings: warnings.slice(0, 8)
  };
}

function lvmDevicePreflightLines(variableName, options = {}) {
  const device = `"$${variableName}"`;
  const lines = [
    `if [ ! -b ${device} ]; then printf '%s\\n' 'OrbitDesk: block device not found' >&2; exit 20; fi`,
    `if { command -v findmnt >/dev/null 2>&1 && findmnt -rn -S ${device} -o TARGET 2>/dev/null | grep -q .; } || { command -v lsblk >/dev/null 2>&1 && lsblk -nr -o MOUNTPOINT ${device} 2>/dev/null | grep -q '[^[:space:]]'; }; then printf '%s\\n' 'OrbitDesk: device is mounted' >&2; exit 21; fi`,
    `if command -v swapon >/dev/null 2>&1 && swapon --show=NAME --noheadings 2>/dev/null | grep -Fxq ${device}; then printf '%s\\n' 'OrbitDesk: device is active swap' >&2; exit 22; fi`
  ];
  if (options.requireNoChildren) {
    lines.push(
      `rows=$(lsblk -nr -o NAME ${device} 2>/dev/null | wc -l | tr -d ' ')`,
      `if [ "\${rows:-0}" -gt 1 ]; then printf '%s\\n' 'OrbitDesk: device has child partitions or mappings' >&2; exit 23; fi`
    );
  }
  if (options.requireNotPv) {
    lines.push(
      `if command -v pvs >/dev/null 2>&1 && pvs --noheadings -o pv_name ${device} 2>/dev/null | awk '{$1=$1};1' | grep -Fxq ${device}; then printf '%s\\n' 'OrbitDesk: device is already an LVM physical volume' >&2; exit 24; fi`
    );
  }
  if (options.requirePv) {
    lines.push(
      `if ! command -v pvs >/dev/null 2>&1 || ! pvs --noheadings -o pv_name ${device} 2>/dev/null | awk '{$1=$1};1' | grep -Fxq ${device}; then printf '%s\\n' 'OrbitDesk: device is not an LVM physical volume' >&2; exit 24; fi`
    );
  }
  if (options.requireUnusedPv) {
    lines.push(
      `if command -v pvs >/dev/null 2>&1; then vg_used=$(pvs --noheadings -o vg_name ${device} 2>/dev/null | tr -d ' ' | head -n 1); if [ -n "$vg_used" ]; then printf '%s\\n' 'OrbitDesk: physical volume is already assigned to a volume group' >&2; exit 25; fi; fi`
    );
  }
  if (options.requireNoSignature) {
    lines.push(
      `if command -v blkid >/dev/null 2>&1; then existing_sig=$(blkid -p -o value -s TYPE ${device} 2>/dev/null || true); if [ -n "$existing_sig" ]; then printf '%s\\n' 'OrbitDesk: device already contains a filesystem or signature' >&2; exit 26; fi; fi`,
      `if command -v lsblk >/dev/null 2>&1; then existing_fs=$(lsblk -dn -o FSTYPE ${device} 2>/dev/null | tr -d ' '); if [ -n "$existing_fs" ]; then printf '%s\\n' 'OrbitDesk: device already contains a filesystem or signature' >&2; exit 26; fi; fi`
    );
  }
  return lines;
}

function lvmLogicalVolumePathLines(variableName = "lv_path") {
  return [
    `if [ ! -e "$${variableName}" ]; then printf '%s\\n' 'OrbitDesk: logical volume not found' >&2; exit 27; fi`,
    `root_source=$(findmnt -rn -o SOURCE / 2>/dev/null || true)`,
    `if [ -n "$root_source" ] && [ "$root_source" = "$${variableName}" ]; then printf '%s\\n' 'OrbitDesk: refusing to modify root logical volume' >&2; exit 28; fi`
  ];
}

function lvmLogicalVolumeMountedLines(variableName = "lv_path") {
  return [
    `if { command -v findmnt >/dev/null 2>&1 && findmnt -rn -S "$${variableName}" -o TARGET 2>/dev/null | grep -q .; } || { command -v lsblk >/dev/null 2>&1 && lsblk -nr -o MOUNTPOINT "$${variableName}" 2>/dev/null | grep -q '[^[:space:]]'; }; then printf '%s\\n' 'OrbitDesk: logical volume is mounted' >&2; exit 29; fi`,
    `if command -v swapon >/dev/null 2>&1 && swapon --show=NAME --noheadings 2>/dev/null | grep -Fxq "$${variableName}"; then printf '%s\\n' 'OrbitDesk: logical volume is active swap' >&2; exit 30; fi`
  ];
}

function lvmLogicalVolumeChildLines(variableName = "lv_path") {
  return [
    `rows=$(lsblk -nr -o NAME "$${variableName}" 2>/dev/null | wc -l | tr -d ' ')`,
    `if [ "\${rows:-0}" -gt 1 ]; then printf '%s\\n' 'OrbitDesk: logical volume has active child mappings or partitions' >&2; exit 41; fi`
  ];
}

function buildLvmActionCommand(actionInput, payloadInput = {}) {
  const body = actionInput && typeof actionInput === "object"
    ? { ...payloadInput, ...actionInput }
    : { ...payloadInput, action: actionInput };
  const request = normalizeLvmActionRequest(body);
  const action = request.action;
  let lines = [];
  let destructive = true;
  let confirmationLabel = "";
  let description = "";
  let timeoutMs = 60_000;
  let stdinText;
  if (action === "pvCreate") {
    lines = [
      "set -e",
      `device=${shellSingleQuote(request.device)}`,
      ...lvmDevicePreflightLines("device", {
        requireNoChildren: true,
        requireNotPv: true,
        requireNoSignature: true
      }),
      `if ! command -v pvcreate >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: pvcreate is unavailable' >&2; exit 127; fi`,
      `pvcreate --yes "$device"`,
      "printf '__OD_LVM_ACTION_OK__=pvCreate\\n'"
    ];
    confirmationLabel = `创建物理卷 ${request.device}`;
    description = "在指定块设备上写入 LVM 物理卷元数据（不可撤销，需设备为空且未挂载）";
  } else if (action === "vgCreate") {
    lines = [
      "set -e",
      `vg_name=${shellSingleQuote(request.name)}`,
      ...request.devices.flatMap((device, index) => [
        `device_${index + 1}=${shellSingleQuote(device)}`,
        ...lvmDevicePreflightLines(`device_${index + 1}`, {
          requirePv: true,
          requireUnusedPv: true
        })
      ]),
      `if ! command -v vgcreate >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: vgcreate is unavailable' >&2; exit 127; fi`,
      `if vgs --noheadings -o vg_name "$vg_name" 2>/dev/null | awk '{$1=$1};1' | grep -Fxq "$vg_name"; then printf '%s\\n' 'OrbitDesk: volume group already exists' >&2; exit 31; fi`,
      `vgcreate "$vg_name" ${request.devices.map((_, index) => `"$device_${index + 1}"`).join(" ")}`,
      "printf '__OD_LVM_ACTION_OK__=vgCreate\\n'"
    ];
    confirmationLabel = `创建卷组 ${request.name}`;
    description = `使用 ${request.devices.length} 个物理卷创建卷组`;
  } else if (action === "lvCreate") {
    const bytes = request.sizeMiB * 1024 * 1024;
    lines = [
      "set -e",
      `vg_name=${shellSingleQuote(request.vg)}`,
      `lv_name=${shellSingleQuote(request.lv)}`,
      `size_mb=${request.sizeMiB}`,
      `need_bytes=${bytes}`,
      `if ! command -v lvcreate >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: lvcreate is unavailable' >&2; exit 127; fi`,
      `if ! vgs --noheadings -o vg_name "$vg_name" 2>/dev/null | awk '{$1=$1};1' | grep -Fxq "$vg_name"; then printf '%s\\n' 'OrbitDesk: volume group not found' >&2; exit 34; fi`,
      `if lvs --noheadings -o lv_name,vg_name 2>/dev/null | awk -v lv="$lv_name" -v vg="$vg_name" '$1 == lv && $2 == vg { found=1 } END { exit(found ? 0 : 1) }'; then printf '%s\\n' 'OrbitDesk: logical volume already exists' >&2; exit 35; fi`,
      `free_bytes=$(vgs --noheadings --units b --nosuffix -o vg_free "$vg_name" 2>/dev/null | awk '{$1=$1};1' | head -n 1)`,
      `case "$free_bytes" in ''|*[!0-9]*) printf '%s\\n' 'OrbitDesk: unable to read volume group free space' >&2; exit 36;; esac`,
      `if [ "$free_bytes" -lt "$need_bytes" ]; then printf '%s\\n' 'OrbitDesk: insufficient volume group free space' >&2; exit 37; fi`,
      `lvcreate --size "\${size_mb}M" --name "$lv_name" "$vg_name"`,
      "printf '__OD_LVM_ACTION_OK__=lvCreate\\n'"
    ];
    confirmationLabel = `创建逻辑卷 ${request.vg}/${request.lv}`;
    description = `从卷组 ${request.vg} 分配 ${request.sizeMiB} MiB`;
  } else if (action === "lvExtend") {
    const bytes = request.sizeMiB * 1024 * 1024;
    lines = [
      "set -e",
      `vg_name=${shellSingleQuote(request.vg)}`,
      `lv_name=${shellSingleQuote(request.lv)}`,
      `size_mb=${request.sizeMiB}`,
      `need_bytes=${bytes}`,
      `if ! command -v lvextend >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: lvextend is unavailable' >&2; exit 127; fi`,
      `lv_path=$(lvs --noheadings -o lv_path "$vg_name/$lv_name" 2>/dev/null | awk '{$1=$1};1' | head -n 1)`,
      `if [ -z "$lv_path" ]; then printf '%s\\n' 'OrbitDesk: logical volume not found' >&2; exit 27; fi`,
      ...lvmLogicalVolumePathLines("lv_path"),
      `free_bytes=$(vgs --noheadings --units b --nosuffix -o vg_free "$vg_name" 2>/dev/null | awk '{$1=$1};1' | head -n 1)`,
      `case "$free_bytes" in ''|*[!0-9]*) printf '%s\\n' 'OrbitDesk: unable to read volume group free space' >&2; exit 36;; esac`,
      `if [ "$free_bytes" -lt "$need_bytes" ]; then printf '%s\\n' 'OrbitDesk: insufficient volume group free space' >&2; exit 37; fi`,
      `lvextend ${request.resizeFilesystem ? "-r " : ""}--size "+\${size_mb}M" "$lv_path"`,
      "printf '__OD_LVM_ACTION_OK__=lvExtend\\n'"
    ];
    destructive = false;
    confirmationLabel = `扩展逻辑卷 ${request.vg}/${request.lv} +${request.sizeMiB} MiB`;
    description = request.resizeFilesystem
      ? "扩展逻辑卷并尝试在线扩展文件系统（仅支持可识别文件系统）"
      : "仅扩展逻辑卷容量，不自动调整文件系统";
    timeoutMs = 90_000;
  } else if (action === "lvRemove") {
    lines = [
      "set -e",
      `vg_name=${shellSingleQuote(request.vg)}`,
      `lv_name=${shellSingleQuote(request.lv)}`,
      `if ! command -v lvremove >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: lvremove is unavailable' >&2; exit 127; fi`,
      `lv_path=$(lvs --noheadings -o lv_path "$vg_name/$lv_name" 2>/dev/null | awk '{$1=$1};1' | head -n 1)`,
      `if [ -z "$lv_path" ]; then printf '%s\\n' 'OrbitDesk: logical volume not found' >&2; exit 27; fi`,
      ...lvmLogicalVolumePathLines("lv_path"),
      ...lvmLogicalVolumeMountedLines("lv_path"),
      ...lvmLogicalVolumeChildLines("lv_path"),
      `lvremove --yes "$lv_path"`,
      "printf '__OD_LVM_ACTION_OK__=lvRemove\\n'"
    ];
    confirmationLabel = `永久删除逻辑卷 ${request.vg}/${request.lv}`;
    description = "删除前会确认该逻辑卷未挂载、非根卷且非活动 Swap；数据不可恢复";
  } else if (action === "vgRemove") {
    lines = [
      "set -e",
      `vg_name=${shellSingleQuote(request.name)}`,
      `if ! command -v vgremove >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: vgremove is unavailable' >&2; exit 127; fi`,
      `if ! vgs --noheadings -o vg_name "$vg_name" 2>/dev/null | awk '{$1=$1};1' | grep -Fxq "$vg_name"; then printf '%s\\n' 'OrbitDesk: volume group not found' >&2; exit 34; fi`,
      `lv_count=$(vgs --noheadings -o lv_count "$vg_name" 2>/dev/null | awk '{$1=$1};1' | head -n 1)`,
      `if [ "\${lv_count:-1}" -ne 0 ]; then printf '%s\\n' 'OrbitDesk: volume group still contains logical volumes' >&2; exit 38; fi`,
      `root_source=$(findmnt -rn -o SOURCE / 2>/dev/null || true)`,
      `case "$root_source" in "/dev/$vg_name/"*|"/dev/mapper/$vg_name-"*) printf '%s\\n' 'OrbitDesk: refusing to remove volume group containing root' >&2; exit 28;; esac`,
      `vgremove --yes "$vg_name"`,
      "printf '__OD_LVM_ACTION_OK__=vgRemove\\n'"
    ];
    confirmationLabel = `永久删除卷组 ${request.name}`;
    description = "仅允许删除不含逻辑卷且不承载根文件系统的卷组";
  } else if (action === "pvRemove") {
    lines = [
      "set -e",
      `device=${shellSingleQuote(request.device)}`,
      ...lvmDevicePreflightLines("device", {
        requireNoChildren: true,
        requirePv: true,
        requireUnusedPv: true
      }),
      `if ! command -v pvremove >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: pvremove is unavailable' >&2; exit 127; fi`,
      `pvremove --yes "$device"`,
      "printf '__OD_LVM_ACTION_OK__=pvRemove\\n'"
    ];
    confirmationLabel = `永久移除物理卷 ${request.device}`;
    description = "仅允许移除未加入卷组、未挂载、无子设备的物理卷";
  } else if (action === "luksFormat") {
    lines = [
      "set -e",
      `device=${shellSingleQuote(request.device)}`,
      ...lvmDevicePreflightLines("device", {
        requireNoChildren: true,
        requireNotPv: true,
        requireNoSignature: true
      }),
      `if ! command -v cryptsetup >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: cryptsetup is unavailable' >&2; exit 127; fi`,
      `cryptsetup luksFormat --batch-mode --type luks2 --key-file - "$device"`,
      "printf '__OD_LVM_ACTION_OK__=luksFormat\\n'"
    ];
    stdinText = `${request.passphrase}\n`;
    confirmationLabel = `将 ${request.device} 格式化为 LUKS2`;
    description = "格式化会销毁设备现有数据，口令仅通过标准输入传入";
    timeoutMs = 120_000;
  } else if (action === "luksOpen") {
    lines = [
      "set -e",
      `device=${shellSingleQuote(request.device)}`,
      `mapping_name=${shellSingleQuote(request.mappingName)}`,
      `if ! command -v cryptsetup >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: cryptsetup is unavailable' >&2; exit 127; fi`,
      `if [ ! -b "$device" ]; then printf '%s\\n' 'OrbitDesk: block device not found' >&2; exit 20; fi`,
      `if ! cryptsetup isLuks "$device" >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: device is not a LUKS container' >&2; exit 39; fi`,
      `if [ -e "/dev/mapper/$mapping_name" ] || cryptsetup status "$mapping_name" >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: mapping already exists' >&2; exit 40; fi`,
      `cryptsetup open --type luks --key-file - "$device" "$mapping_name"`,
      "printf '__OD_LVM_ACTION_OK__=luksOpen\\n'"
    ];
    stdinText = `${request.passphrase}\n`;
    confirmationLabel = `打开 LUKS 映射 ${request.mappingName}`;
    description = "使用标准输入口令解锁 LUKS 容器并创建映射设备";
  } else {
    lines = [
      "set -e",
      `mapping_name=${shellSingleQuote(request.mappingName)}`,
      `mapping_path="/dev/mapper/$mapping_name"`,
      `if ! command -v cryptsetup >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: cryptsetup is unavailable' >&2; exit 127; fi`,
      `if [ ! -e "$mapping_path" ] && ! cryptsetup status "$mapping_name" >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: LUKS mapping not found' >&2; exit 37; fi`,
      `root_source=$(findmnt -rn -o SOURCE / 2>/dev/null || true)`,
      `if [ -n "$root_source" ] && [ "$root_source" = "$mapping_path" ]; then printf '%s\\n' 'OrbitDesk: refusing to close root LUKS mapping' >&2; exit 28; fi`,
      ...lvmLogicalVolumeMountedLines("mapping_path"),
      `cryptsetup close "$mapping_name"`,
      "printf '__OD_LVM_ACTION_OK__=luksClose\\n'"
    ];
    destructive = false;
    confirmationLabel = `关闭 LUKS 映射 ${request.mappingName}`;
    description = "关闭前会确认映射未挂载、非根卷且非活动 Swap";
  }
  return {
    ok: true,
    action,
    command: lines.join("\n"),
    ...(stdinText !== undefined ? { stdin: stdinText, stdinText, stdinMode: "luks-passphrase" } : {}),
    timeoutMs,
    maxOutputBytes: 256 * 1024,
    destructive,
    requiresSudo: true,
    confirmationLabel,
    description
  };
}

function buildRoutingCommand() {
  return [
    "printf '__OD_BACKEND__\\n'",
    "if command -v nmcli >/dev/null 2>&1 && nmcli -t -f RUNNING general status 2>/dev/null | grep -q running; then echo networkmanager; elif command -v netplan >/dev/null 2>&1 && [ -d /etc/netplan ]; then echo netplan; elif command -v networkctl >/dev/null 2>&1 && [ -d /etc/systemd/network ]; then echo systemd-networkd; else echo unsupported; fi",
    "printf '__OD_VLANS__\\n'",
    "{ if command -v ip >/dev/null 2>&1; then ip -d link show type vlan 2>/dev/null; elif command -v netstat >/dev/null 2>&1; then netstat -i 2>/dev/null; fi; } | head -n 120",
    "printf '__OD_ROUTES__\\n'",
    "{ if command -v ip >/dev/null 2>&1; then ip route show 2>/dev/null; elif command -v netstat >/dev/null 2>&1; then netstat -rn 2>/dev/null; fi; } | head -n 120"
  ].join("\n");
}

function parseRoutingInfo(stdout) {
  const sections = splitMarkedSections(stdout, [
    "BACKEND",
    "VLANS",
    "ROUTES"
  ]);
  const backendValue = compactLines(sections.BACKEND.join("\n"), 2).pop() || "unsupported";
  const backend = ["networkmanager", "netplan", "systemd-networkd"].includes(backendValue)
    ? backendValue
    : "unsupported";
  const vlanLines = compactLines(sections.VLANS.join("\n"), 120);
  const vlans = [];
  let currentVlan = null;
  for (const line of vlanLines) {
    const header = line.match(/^(\d+):\s+([^:@\s]+)(?:@([^:\s]+))?:\s+<([^>]*)>(.*)$/);
    if (header) {
      const flags = String(header[4] || "").split(",").filter(Boolean).slice(0, 16);
      const stateMatch = header[5].match(/\bstate\s+([A-Za-z0-9_-]+)/i);
      const idMatch = header[5].match(/\bid\s+(\d+)\b/i);
      currentVlan = {
        name: String(header[2] || "").slice(0, 64),
        parent: String(header[3] || "").slice(0, 64),
        id: idMatch ? Number(idMatch[1]) : null,
        state: stateMatch
          ? stateMatch[1].toLowerCase()
          : flags.includes("UP")
            ? "up"
            : "down",
        flags
      };
      vlans.push(currentVlan);
      continue;
    }
    if (!currentVlan || currentVlan.id !== null) continue;
    const idMatch = line.match(/\bid\s+(\d+)\b/i);
    if (idMatch) currentVlan.id = Number(idMatch[1]);
    const parentMatch = line.match(/\bparent\s+([A-Za-z0-9_.:-]+)/i);
    if (parentMatch && !currentVlan.parent) currentVlan.parent = parentMatch[1].slice(0, 64);
  }
  const routes = [];
  for (const line of compactLines(sections.ROUTES.join("\n"), 120)) {
    const trimmed = line.trim();
    if (!trimmed ||
        /^Routing tables?/i.test(trimmed) ||
        /^Internet6?:/i.test(trimmed) ||
        /^Destination\s+/i.test(trimmed) ||
        /^Kernel IP routing table/i.test(trimmed)) {
      continue;
    }
    const tokens = trimmed.split(/\s+/);
    const destination = String(tokens[0] || "").slice(0, 128);
    if (!destination) continue;
    const valueAfter = (key) => {
      const index = tokens.findIndex((token) => token.toLowerCase() === key);
      return index >= 0 ? String(tokens[index + 1] || "").slice(0, 128) : "";
    };
    const metricRaw = valueAfter("metric");
    const metric = /^\d+$/.test(metricRaw) ? Number(metricRaw) : null;
    routes.push({
      destination,
      via: valueAfter("via"),
      device: valueAfter("dev"),
      metric,
      protocol: valueAfter("proto"),
      scope: valueAfter("scope"),
      source: valueAfter("src"),
      table: valueAfter("table"),
      raw: trimmed.slice(0, 300)
    });
    if (routes.length >= 120) break;
  }
  return {
    ok: true,
    backend,
    vlans: vlans.slice(0, 60),
    routes
  };
}

function normalizeAbsolutePath(value, label, options = {}) {
  const raw = String(value || "").trim();
  if (!raw || raw.length > 512 || !raw.startsWith("/") ||
      /[\u0000-\u001f\u007f]/.test(raw)) {
    throw new Error(`${label}必须是绝对路径`);
  }
  const parts = raw.split("/");
  if (parts.includes("..")) throw new Error(`${label}不能包含上级目录`);
  const normalized = raw.replace(/\/+/g, "/").replace(/\/$/, "") || "/";
  if (normalized === "/" && options.allowRoot !== true) {
    throw new Error(`${label}不能是根目录`);
  }
  return normalized;
}

function normalizeMountDevice(value, options = {}) {
  const raw = String(value || "").trim();
  if (options.allowTmpfs && ["tmpfs", "none"].includes(raw.toLowerCase())) {
    return raw.toLowerCase();
  }
  if (!raw || raw.length > 256 || /[\s\u0000-\u001f\u007f]/.test(raw)) {
    throw new Error("设备路径无效");
  }
  if (/^(?:UUID|LABEL)=[A-Za-z0-9._:-]+$/.test(raw)) return raw;
  if (!/^\/dev\/[A-Za-z0-9._+\-/]+$/.test(raw) || raw.includes("..")) {
    throw new Error("设备路径仅允许 /dev/...、UUID=... 或 LABEL=...");
  }
  return raw;
}

function normalizeMountPoint(value) {
  const normalized = normalizeAbsolutePath(value, "挂载点");
  const forbidden = ["/proc", "/sys", "/dev", "/boot", "/etc", "/usr", "/var", "/bin", "/sbin", "/lib", "/lib64"];
  if (forbidden.some((prefix) => normalized === prefix || normalized.startsWith(`${prefix}/`))) {
    throw new Error("挂载点不能覆盖关键系统目录");
  }
  return normalized;
}

const ALLOWED_FILESYSTEMS = new Set([
  "ext2", "ext3", "ext4", "xfs", "btrfs", "vfat", "exfat", "ntfs", "ntfs3",
  "iso9660", "udf", "f2fs", "zfs", "hfsplus", "apfs", "nfs", "nfs4", "cifs", "smb3", "tmpfs"
]);

function normalizeFilesystemType(value) {
  const fstype = String(value || "").trim().toLowerCase();
  if (!ALLOWED_FILESYSTEMS.has(fstype)) {
    throw new Error("不支持或无效的文件系统类型");
  }
  return fstype;
}

function normalizeMountOptions(value) {
  const raw = String(value || "").trim();
  if (!raw) return "defaults";
  if (raw.length > 240) throw new Error("挂载选项过长");
  const options = raw.split(",").map((item) => item.trim()).filter(Boolean);
  if (!options.length) return "defaults";
  const allowed = /^(?:defaults|ro|rw|noatime|relatime|nodiratime|nosuid|nodev|noexec|sync|async|dirsync|nofail|uid=\d{1,10}|gid=\d{1,10}|umask=[0-7]{3,4}|mode=[0-7]{3,4}|size=\d{1,12}[kKmMgG]?|x-systemd\.automount)$/;
  if (options.some((option) => !allowed.test(option))) {
    throw new Error("挂载选项包含不允许的参数");
  }
  return [...new Set(options)].join(",");
}

function normalizeSwapPath(value) {
  const normalized = normalizeAbsolutePath(value, "Swap 文件路径");
  const forbidden = ["/proc", "/sys", "/dev", "/boot", "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64"];
  if (forbidden.some((prefix) => normalized === prefix || normalized.startsWith(`${prefix}/`))) {
    throw new Error("Swap 文件不能位于关键系统目录");
  }
  if (/\s/.test(normalized)) throw new Error("Swap 文件路径不能包含空白字符");
  return normalized;
}

function normalizeBackupId(value) {
  const id = String(value || "").trim();
  if (!/^(?:network|fstab)-[A-Za-z0-9_.-]{1,180}\.bak$/.test(id) || id.includes("..")) {
    throw new Error("备份标识无效");
  }
  return id;
}

function backupStamp() {
  const stamp = new Date().toISOString().replace(/[-:.TZ]/g, "").slice(0, 14);
  return `${stamp}-${crypto.randomBytes(3).toString("hex")}`;
}

function buildMountCommand(input = {}) {
  const fstype = normalizeFilesystemType(input.fstype);
  const device = normalizeMountDevice(
    input.device || (fstype === "tmpfs" ? "tmpfs" : ""),
    { allowTmpfs: fstype === "tmpfs" }
  );
  const mountpoint = normalizeMountPoint(input.mountpoint);
  const options = normalizeMountOptions(input.options);
  const persist = input.persist === true;
  const backupId = persist ? `fstab-${backupStamp()}.bak` : "";
  const backupPath = backupId ? `/var/lib/orbitdesk/backups/${backupId}` : "";
  const lines = [
    "set -e",
    `device=${shellSingleQuote(device)}`,
    `mountpoint=${shellSingleQuote(mountpoint)}`,
    `fstype=${shellSingleQuote(fstype)}`,
    `options=${shellSingleQuote(options)}`,
    `backup=${shellSingleQuote(backupPath)}`,
    "if [ -e \"$mountpoint\" ] && [ ! -d \"$mountpoint\" ]; then printf '%s\\n' 'OrbitDesk: mount point is not a directory' >&2; exit 20; fi",
    "mkdir -p -- \"$mountpoint\"",
    "if [ -n \"$backup\" ]; then mkdir -p /var/lib/orbitdesk/backups; cp -a /etc/fstab \"$backup\"; printf '%s\\n%s\\n' '/etc/fstab' 'fstab' > \"$backup.meta\"; fi",
    "if ! mount -t \"$fstype\" -o \"$options\" \"$device\" \"$mountpoint\"; then",
    "  if [ -n \"$backup\" ]; then rm -f \"$backup\" \"$backup.meta\"; fi",
    "  exit 1",
    "fi",
    "if [ -n \"$backup\" ]; then",
    "  if ! printf '%s %s %s %s 0 0\\n' \"$device\" \"$mountpoint\" \"$fstype\" \"$options\" >> /etc/fstab; then",
    "    cp -a \"$backup\" /etc/fstab; umount \"$mountpoint\" >/dev/null 2>&1 || true; exit 1",
    "  fi",
    "  if command -v findmnt >/dev/null 2>&1 && ! findmnt --verify >/dev/null 2>&1; then",
    "    cp -a \"$backup\" /etc/fstab; umount \"$mountpoint\" >/dev/null 2>&1 || true; exit 1",
    "  fi",
    "fi",
    "printf '__OD_BACKUP__=%s\\n' \"$backup\""
  ];
  return {
    device,
    mountpoint,
    fstype,
    options,
    persist,
    backupId,
    backupPath,
    command: lines.join("\n")
  };
}

function buildUnmountCommand(mountpointInput) {
  const mountpoint = normalizeMountPoint(mountpointInput);
  return {
    mountpoint,
    command: `umount ${shellSingleQuote(mountpoint)}`
  };
}

function normalizeSwapSizeMb(value) {
  const sizeMb = Number(value);
  if (!Number.isInteger(sizeMb) || sizeMb < 16 || sizeMb > 1048576) {
    throw new Error("Swap 大小必须是 16–1048576 MB 的整数");
  }
  return sizeMb;
}

function buildSwapCreateCommand(input = {}) {
  const swapPath = normalizeSwapPath(input.path);
  const sizeMb = normalizeSwapSizeMb(input.sizeMb);
  const backupId = `fstab-${backupStamp()}.bak`;
  const backupPath = `/var/lib/orbitdesk/backups/${backupId}`;
  const lines = [
    "set -e",
    `swapfile=${shellSingleQuote(swapPath)}`,
    `size_mb=${sizeMb}`,
    `backup=${shellSingleQuote(backupPath)}`,
    "if [ -e \"$swapfile\" ]; then printf '%s\\n' 'OrbitDesk: swap path already exists' >&2; exit 17; fi",
    "if swapon --show=NAME --noheadings 2>/dev/null | grep -Fxq \"$swapfile\"; then printf '%s\\n' 'OrbitDesk: swap is already active' >&2; exit 17; fi",
    "mkdir -p -- \"$(dirname \"$swapfile\")\"",
    "if command -v fallocate >/dev/null 2>&1; then fallocate -l \"${size_mb}M\" \"$swapfile\"; else dd if=/dev/zero of=\"$swapfile\" bs=1M count=\"$size_mb\" status=none; fi",
    "chmod 600 \"$swapfile\"",
    "mkswap \"$swapfile\" >/dev/null",
    "if ! swapon \"$swapfile\"; then rm -f \"$swapfile\"; exit 1; fi",
    "if [ -f /etc/fstab ]; then",
    "  mkdir -p /var/lib/orbitdesk/backups",
    "  cp -a /etc/fstab \"$backup\"",
    "  printf '%s\\n%s\\n' '/etc/fstab' 'fstab' > \"$backup.meta\"",
    "  if ! printf '%s none swap sw 0 0\\n' \"$swapfile\" >> /etc/fstab; then",
    "    swapoff \"$swapfile\" >/dev/null 2>&1 || true; rm -f \"$swapfile\"; cp -a \"$backup\" /etc/fstab; rm -f \"$backup\" \"$backup.meta\"; exit 1",
    "  fi",
    "fi",
    "printf '__OD_BACKUP__=%s\\n' \"$backup\""
  ];
  return {
    path: swapPath,
    sizeMb,
    backupId,
    backupPath,
    command: lines.join("\n")
  };
}

function buildSwapRemoveCommand(pathInput) {
  const swapPath = normalizeSwapPath(pathInput);
  const backupId = `fstab-${backupStamp()}.bak`;
  const backupPath = `/var/lib/orbitdesk/backups/${backupId}`;
  const lines = [
    "set -e",
    `swapfile=${shellSingleQuote(swapPath)}`,
    `backup=${shellSingleQuote(backupPath)}`,
    "if ! swapon --show=NAME --noheadings 2>/dev/null | grep -Fxq \"$swapfile\"; then printf '%s\\n' 'OrbitDesk: swap is not active' >&2; exit 1; fi",
    "swapoff \"$swapfile\"",
    "if [ -f /etc/fstab ]; then",
    "  mkdir -p /var/lib/orbitdesk/backups",
    "  cp -a /etc/fstab \"$backup\"",
    "  printf '%s\\n%s\\n' '/etc/fstab' 'fstab' > \"$backup.meta\"",
    "  rc=0; grep -vF -- \"$swapfile\" /etc/fstab > /etc/fstab.orbitdesk.tmp || rc=$?",
    "  if [ \"$rc\" -gt 1 ]; then",
    "    rm -f /etc/fstab.orbitdesk.tmp; cp -a \"$backup\" /etc/fstab; swapon \"$swapfile\" >/dev/null 2>&1 || true; exit 1",
    "  fi",
    "  mv /etc/fstab.orbitdesk.tmp /etc/fstab",
    "fi",
    "rm -f \"$swapfile\"",
    "printf '__OD_BACKUP__=%s\\n' \"$backup\""
  ];
  return {
    path: swapPath,
    backupId,
    backupPath,
    command: lines.join("\n")
  };
}

function buildRollbackCommand(backupIdInput) {
  const backupId = normalizeBackupId(backupIdInput);
  const backupPath = `/var/lib/orbitdesk/backups/${backupId}`;
  const lines = [
    "set -e",
    `backup=${shellSingleQuote(backupPath)}`,
    "meta=\"$backup.meta\"",
    "if [ ! -f \"$backup\" ] || [ ! -f \"$meta\" ]; then printf '%s\\n' 'OrbitDesk: backup metadata missing' >&2; exit 2; fi",
    "target=$(sed -n '1p' \"$meta\")",
    "reload=$(sed -n '2p' \"$meta\")",
    "case \"$target\" in",
    "  /etc/fstab|/etc/netplan/*.yaml|/etc/netplan/*.yml|/etc/systemd/network/*.network|/etc/systemd/network/*.conf|/etc/systemd/network/*/*.conf|/etc/NetworkManager/system-connections/*) ;;",
    "  *) printf '%s\\n' 'OrbitDesk: backup target is not allowed' >&2; exit 3 ;;",
    "esac",
    "if [ -s \"$backup\" ]; then cp -a \"$backup\" \"$target\"; else rm -f \"$target\"; fi",
    "case \"$reload\" in",
    "  fstab) ;;",
    "  netplan) if command -v netplan >/dev/null 2>&1; then netplan generate && netplan apply; fi ;;",
    "  networkd:*) iface=${reload#networkd:}; if command -v networkctl >/dev/null 2>&1; then networkctl reload && networkctl reconfigure \"$iface\"; fi ;;",
    "  nm:*) conn=${reload#nm:}; if command -v nmcli >/dev/null 2>&1; then nmcli connection reload && nmcli connection up \"$conn\"; fi ;;",
    "esac",
    "printf '__OD_ROLLED_BACK__=%s\\n' \"$target\""
  ];
  return {
    backupId,
    backupPath,
    command: lines.join("\n")
  };
}

function normalizeServiceUnit(value) {
  const unit = String(value || "").trim();
  if (!/^[A-Za-z0-9][A-Za-z0-9_.@:-]{0,119}\.service$/.test(unit) || unit.includes("..")) {
    throw new Error("服务单元名称无效");
  }
  return unit;
}

function normalizeServiceAction(value) {
  const action = String(value || "").trim().toLowerCase();
  if (!["start", "stop", "restart", "enable", "disable"].includes(action)) {
    throw new Error("服务操作无效");
  }
  return action;
}

function buildServiceActionCommand(unitInput, actionInput) {
  const unit = normalizeServiceUnit(unitInput);
  const action = normalizeServiceAction(actionInput);
  const command = [
    `systemctl ${action} ${shellSingleQuote(unit)}`,
    "rc=$?",
    "printf '__OD_ACTIVE__\\n'",
    `systemctl is-active ${shellSingleQuote(unit)} 2>/dev/null || true`,
    "exit $rc"
  ].join("\n");
  return { unit, action, command };
}

function parseServiceAction(stdout, unitInput, actionInput) {
  const unit = normalizeServiceUnit(unitInput);
  const action = normalizeServiceAction(actionInput);
  const raw = stripControl(stdout);
  const marker = raw.lastIndexOf("__OD_ACTIVE__");
  const active = marker >= 0
    ? raw.slice(marker + "__OD_ACTIVE__".length).split("\n").map((line) => line.trim()).filter(Boolean).pop() || ""
    : "";
  return { unit, action, active };
}

function normalizeContainerId(value) {
  const id = String(value || "").trim();
  if (!/^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$/.test(id) || id.includes("..")) {
    throw new Error("容器标识无效");
  }
  return id;
}

function normalizeContainerAction(value) {
  const action = String(value || "").trim().toLowerCase();
  if (!["start", "stop", "restart"].includes(action)) {
    throw new Error("容器操作无效");
  }
  return action;
}

function normalizeContainerBatchIds(value, options = {}) {
  const raw = Array.isArray(value) ? value : [];
  const ids = [];
  for (const item of raw) {
    const id = normalizeContainerId(item);
    if (!ids.includes(id)) ids.push(id);
  }
  const max = Number.isInteger(options?.max) && options.max >= 1
    ? Math.min(options.max, 50)
    : 50;
  if (!ids.length || ids.length > max) {
    throw new Error(`批量容器列表必须是 1–${max} 个唯一容器`);
  }
  return ids;
}

function buildContainerActionCommand(containerIdInput, actionInput) {
  const containerId = normalizeContainerId(containerIdInput);
  const action = normalizeContainerAction(actionInput);
  return {
    containerId,
    action,
    command: `docker ${action} ${shellSingleQuote(containerId)}`
  };
}

function normalizeLogTail(value) {
  const tail = value === undefined || value === null || value === ""
    ? 200
    : Number(value);
  if (!Number.isInteger(tail) || tail < 1 || tail > 1000) {
    throw new Error("日志行数必须是 1–1000 的整数");
  }
  return tail;
}

function buildContainerLogsCommand(containerIdInput, tailInput) {
  const containerId = normalizeContainerId(containerIdInput);
  const tail = normalizeLogTail(tailInput);
  return {
    containerId,
    tail,
    command: `docker logs --tail ${tail} ${shellSingleQuote(containerId)} 2>&1 | head -c 65536`
  };
}

function parseContainerLogs(stdout, containerIdInput) {
  const containerId = normalizeContainerId(containerIdInput);
  const raw = stripControl(stdout);
  return {
    ok: true,
    containerId,
    logs: raw.slice(0, 65536),
    truncated: raw.length > 65536
  };
}

function buildComposeStatusCommand() {
  return [
    "printf '__OD_COMPOSE__\\n'",
    "if command -v docker >/dev/null 2>&1; then",
    "  if docker compose version >/dev/null 2>&1; then",
    "    docker compose ls --all --format json 2>/dev/null || docker compose ls --all 2>/dev/null || true",
    "  elif command -v docker-compose >/dev/null 2>&1; then",
    "    docker-compose ls --all 2>/dev/null || true",
    "  else",
    "    printf '__OD_NO_COMPOSE__\\n'",
    "  fi",
    "else",
    "  printf '__OD_NO_DOCKER__\\n'",
    "fi"
  ].join("\n");
}

function parseComposeStatus(stdout) {
  const raw = stripControl(stdout);
  const marker = raw.lastIndexOf("__OD_COMPOSE__");
  const body = (marker >= 0 ? raw.slice(marker + "__OD_COMPOSE__".length) : raw)
    .trim();
  if (!body || body.includes("__OD_NO_DOCKER__")) {
    return {
      ok: true,
      available: false,
      error: body.includes("__OD_NO_DOCKER__") ? "未检测到 Docker" : "",
      projects: []
    };
  }
  if (body.includes("__OD_NO_COMPOSE__")) {
    return {
      ok: true,
      available: false,
      error: "未检测到 Docker Compose 插件或 docker-compose",
      projects: []
    };
  }
  if (/permission denied|cannot connect to the docker daemon|docker\.sock|unknown shorthand flag|is not a docker command/i.test(body)) {
    return {
      ok: true,
      available: false,
      error: body.split("\n").map((line) => line.trim()).filter(Boolean).slice(0, 2).join(" · ").slice(0, 300),
      projects: []
    };
  }
  const projects = [];
  const push = (item) => {
    if (!item || typeof item !== "object") return;
    const name = String(item.Name || item.name || "").trim();
    if (!name) return;
    const configFiles = Array.isArray(item.ConfigFiles)
      ? item.ConfigFiles.map(String).filter(Boolean)
      : String(item.ConfigFiles || item.configFiles || "")
          .split(",")
          .map((value) => value.trim())
          .filter(Boolean);
    projects.push({
      name,
      status: String(item.Status || item.status || "").trim(),
      configFiles: configFiles.slice(0, 16),
      workingDir: String(item.WorkingDir || item.workingDir || "").trim()
    });
  };
  let parsedJson = false;
  try {
    const parsed = JSON.parse(body);
    if (Array.isArray(parsed)) {
      parsed.forEach(push);
      parsedJson = true;
    }
  } catch {}
  if (!parsedJson) {
    for (const line of body.split("\n")) {
      const trimmed = line.trim();
      if (!trimmed || /^NAME\s+/i.test(trimmed)) continue;
      try {
        const parsed = JSON.parse(trimmed);
        if (parsed && typeof parsed === "object") {
          push(parsed);
          parsedJson = true;
          continue;
        }
      } catch {}
      const tokens = trimmed.split(/\s+/);
      if (tokens.length < 2) continue;
      const name = tokens[0];
      const configFiles = tokens.length >= 3 ? tokens.slice(2).join(" ") : "";
      const status = tokens.length >= 3 ? tokens[1] : tokens.slice(1).join(" ");
      push({
        name,
        status,
        configFiles
      });
    }
  }
  return {
    ok: true,
    available: true,
    error: "",
    projects: projects.slice(0, 40)
  };
}

function normalizeComposeProject(value) {
  const project = String(value || "").trim();
  if (!/^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(project) || project.includes("..")) {
    throw new Error("Compose 项目名称无效");
  }
  return project;
}

function normalizeComposeConfigFiles(value) {
  const rawItems = Array.isArray(value)
    ? value
    : String(value || "").split(/[\n,]+/);
  const files = [];
  for (const raw of rawItems) {
    const item = String(raw || "").trim();
    if (!item) continue;
    if (/[;|&$`<>]/.test(item)) {
      throw new Error("Compose 配置文件路径包含不允许的字符");
    }
    if (/[\u007f-\u009f\u200e\u200f\u202a-\u202e\u2066-\u2069]/.test(item)) {
      throw new Error("Compose 配置文件路径包含控制字符");
    }
    const normalized = normalizeAbsolutePath(item, "Compose 配置文件");
    if (normalized.split("/").includes(".")) {
      throw new Error("Compose 配置文件路径不能包含当前目录");
    }
    const lowerNormalized = normalized.toLowerCase();
    if (COMPOSE_CONFIG_FORBIDDEN_ROOTS.some((root) =>
      lowerNormalized === root || lowerNormalized.startsWith(`${root}/`)
    )) {
      throw new Error("Compose 配置文件不能位于关键系统目录");
    }
    if (!/\.ya?ml$/i.test(normalized)) {
      throw new Error("Compose 配置文件必须使用 .yml 或 .yaml 扩展名");
    }
    if (!files.includes(normalized)) files.push(normalized);
  }
  if (!files.length || files.length > COMPOSE_CONFIG_MAX_FILES) {
    throw new Error("Compose 配置文件数量必须是 1–16 个");
  }
  return files;
}

function createComposeSnapshotId() {
  const stamp = new Date().toISOString().replace(/[-:.TZ]/g, "").slice(0, 14);
  return `cs-${stamp}-${crypto.randomBytes(4).toString("hex")}`;
}

function normalizeComposeSnapshotId(value) {
  const id = String(value || "").trim();
  const match = id.match(/^cs-([0-9]{14})-([0-9a-f]{8})$/);
  if (!match) {
    throw new Error("Compose 快照标识无效");
  }
  const stamp = match[1];
  const iso = `${stamp.slice(0, 4)}-${stamp.slice(4, 6)}-${stamp.slice(6, 8)}T${stamp.slice(8, 10)}:${stamp.slice(10, 12)}:${stamp.slice(12, 14)}.000Z`;
  const timestamp = Date.parse(iso);
  if (!Number.isFinite(timestamp) ||
      new Date(timestamp).toISOString().replace(/[-:.TZ]/g, "").slice(0, 14) !== stamp) {
    throw new Error("Compose 快照标识无效");
  }
  return id;
}

function normalizeComposeSnapshotKind(value) {
  const kind = String(value || "manual").trim().toLowerCase();
  if (!["manual", "pre-restore"].includes(kind)) {
    throw new Error("Compose 快照类型无效");
  }
  return kind;
}

function normalizeComposeAction(value) {
  const action = String(value || "").trim().toLowerCase();
  if (!["start", "stop", "restart", "up", "down", "pull", "build", "recreate"].includes(action)) {
    throw new Error("Compose 操作无效");
  }
  return action;
}

function normalizeComposeBatchAction(value) {
  const action = normalizeComposeAction(value);
  if (!["start", "stop", "restart", "up", "pull", "build", "recreate"].includes(action)) {
    throw new Error("批量 Compose 操作无效");
  }
  return action;
}

function normalizeComposeBatchItems(value) {
  const raw = Array.isArray(value) ? value : [];
  if (!raw.length || raw.length > 10) {
    throw new Error("批量 Compose 项目必须是 1–10 个");
  }
  const projects = [];
  const seen = new Set();
  for (const item of raw) {
    const project = normalizeComposeProject(item?.project ?? item?.name);
    if (seen.has(project)) {
      throw new Error(`Compose 项目重复：${project}`);
    }
    seen.add(project);
    const configFiles = normalizeComposeConfigFiles(
      item?.configFiles ?? item?.files
    );
    projects.push({ project, configFiles });
  }
  return projects;
}

function buildComposeActionCommand(input = {}) {
  const project = normalizeComposeProject(input.project);
  const configFiles = normalizeComposeConfigFiles(input.configFiles);
  const action = normalizeComposeAction(input.action);
  const actionArgs = action === "recreate"
    ? ["up", "-d", "--force-recreate"]
    : action === "up"
      ? ["up", "-d"]
      : [action];
  const args = [
    "-p",
    shellSingleQuote(project),
    ...configFiles.flatMap((file) => ["-f", shellSingleQuote(file)]),
    ...actionArgs
  ];
  const commandArgs = args.join(" ");
  const command = [
    "if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1; then",
    `  docker compose ${commandArgs}`,
    "elif command -v docker-compose >/dev/null 2>&1; then",
    `  docker-compose ${commandArgs}`,
    "else",
    "  printf '%s\\n' 'OrbitDesk: Docker Compose is unavailable' >&2",
    "  exit 127",
    "fi"
  ].join("\n");
  return {
    project,
    configFiles,
    action,
    command
  };
}

function composeShellHelpers() {
  return [
    "compose_fail() { printf 'OrbitDesk: %s\\n' \"$1\" >&2; exit 1; }",
    "orbit_hash_file() {",
    "  if command -v sha256sum >/dev/null 2>&1; then",
    "    sha256sum \"$1\" | awk '{print $1}'",
    "  elif command -v shasum >/dev/null 2>&1; then",
    "    shasum -a 256 \"$1\" | awk '{print $1}'",
    "  elif command -v openssl >/dev/null 2>&1; then",
    "    openssl dgst -sha256 \"$1\" | awk '{print $NF}'",
    "  else",
    "    printf '%s\\n' 'OrbitDesk: SHA-256 tool is unavailable' >&2",
    "    return 1",
    "  fi",
    "}",
    "orbit_file_size() {",
    "  size=$(wc -c < \"$1\") || return 1",
    "  size=$(printf '%s' \"$size\" | tr -d '[:space:]')",
    "  case \"$size\" in ''|*[!0-9]*) return 1 ;; esac",
    "  printf '%s\\n' \"$size\"",
    "}",
    "orbit_file_mode() {",
    "  mode=$(stat -c '%a' \"$1\" 2>/dev/null) || mode=$(stat -f '%Lp' \"$1\" 2>/dev/null) || return 1",
    "  case \"$mode\" in [0-7]) mode=\"00$mode\" ;; [0-7][0-7]) mode=\"0$mode\" ;; esac",
    "  case \"$mode\" in [0-7][0-7][0-7]|[0-7][0-7][0-7][0-7]) printf '%s\\n' \"$mode\" ;; *) return 1 ;; esac",
    "}",
    "orbit_file_owner() {",
    "  owner=$(stat -c '%u:%g' \"$1\" 2>/dev/null) || owner=$(stat -f '%u:%g' \"$1\" 2>/dev/null) || return 1",
    "  case \"$owner\" in ''|*[!0-9:]*) return 1 ;; *:*:*|:*|*:) return 1 ;; esac",
    "  printf '%s\\n' \"$owner\"",
    "}",
    "orbit_safe_compose_path() {",
    "  raw=$1",
    "  case \"$raw\" in /*) ;; *) return 1 ;; esac",
    "  case \"$raw\" in *//*) return 1 ;; esac",
    "  case \"$raw/\" in */../*|*/./*) return 1 ;; esac",
    "  if [ -L \"$raw\" ]; then return 1; fi",
    "  target_dir=${raw%/*}",
    "  [ -n \"$target_dir\" ] || target_dir='/'",
    "  [ -d \"$target_dir\" ] || return 1",
    "  resolved_dir=$(cd \"$target_dir\" 2>/dev/null && pwd -P) || return 1",
    "  case \"$resolved_dir\" in \"$target_dir\"|/private\"$target_dir\") ;; *) return 1 ;; esac",
    "  return 0",
    "}"
  ];
}

function buildComposeConfigReadCommand(input = {}) {
  const project = normalizeComposeProject(input.project);
  const configFiles = normalizeComposeConfigFiles(input.configFiles);
  const lines = [
    "set -e",
    "umask 077",
    ...composeShellHelpers(),
    "printf '__OD_COMPOSE_CONFIG_READ__\\n'",
    `printf '__OD_PROJECT__=%s\\n' ${shellSingleQuote(project)}`,
    `printf '__OD_FILE_COUNT__=%s\\n' '${configFiles.length}'`,
    "total=0"
  ];
  configFiles.forEach((file, index) => {
    lines.push(
      `file=${shellSingleQuote(file)}`,
      `printf '__OD_FILE_BEGIN__=%s\\n' '${index}'`,
      "printf '__OD_FILE_PATH__=%s\\n' \"$file\"",
      "orbit_safe_compose_path \"$file\" || compose_fail 'Compose 配置路径或其父目录包含符号链接';",
      "if [ -L \"$file\" ]; then compose_fail 'Compose 配置文件不能是符号链接'; fi",
      "if [ ! -e \"$file\" ]; then",
      "  printf '__OD_FILE_STATE__=missing\\n'",
      "  printf '__OD_FILE_SIZE__=0\\n'",
      "  printf '__OD_FILE_MODE__=\\n'",
      "  printf '__OD_FILE_OWNER__=\\n'",
      "  printf '__OD_FILE_SHA256__=\\n'",
      "  printf '__OD_FILE_BASE64__=\\n'",
      "elif [ ! -f \"$file\" ]; then compose_fail 'Compose 配置路径不是普通文件'",
      "else",
      "  size=$(orbit_file_size \"$file\") || compose_fail '无法读取 Compose 配置文件大小'",
      `  if [ "$size" -gt ${COMPOSE_CONFIG_MAX_FILE_BYTES} ]; then compose_fail 'Compose 配置文件超过单文件安全上限'; fi`,
      "  total=$((total + size))",
      `  if [ "$total" -gt ${COMPOSE_CONFIG_MAX_TOTAL_BYTES} ]; then compose_fail 'Compose 配置总大小超过安全上限'; fi`,
      "  mode=$(orbit_file_mode \"$file\") || compose_fail '无法读取 Compose 配置文件权限'",
      "  owner=$(orbit_file_owner \"$file\") || compose_fail '无法读取 Compose 配置文件所有者'",
      "  hash=$(orbit_hash_file \"$file\") || compose_fail '无法计算 Compose 配置文件哈希'",
      "  if [ \"${#hash}\" -ne 64 ]; then compose_fail 'Compose 配置文件哈希无效'; fi",
      "  case \"$hash\" in *[!0-9a-f]*) compose_fail 'Compose 配置文件哈希无效' ;; esac",
      "  encoded=$(base64 < \"$file\") || compose_fail '无法编码 Compose 配置文件'",
      "  encoded=$(printf '%s' \"$encoded\" | tr -d '\\r\\n')",
      "  printf '__OD_FILE_STATE__=present\\n'",
      "  printf '__OD_FILE_SIZE__=%s\\n' \"$size\"",
      "  printf '__OD_FILE_MODE__=%s\\n' \"$mode\"",
      "  printf '__OD_FILE_OWNER__=%s\\n' \"$owner\"",
      "  printf '__OD_FILE_SHA256__=%s\\n' \"$hash\"",
      "  printf '__OD_FILE_BASE64__=%s\\n' \"$encoded\"",
      "fi",
      `printf '__OD_FILE_END__=%s\\n' '${index}'`
    );
  });
  lines.push(
    "printf '__OD_TOTAL_BYTES__=%s\\n' \"$total\"",
    "printf '__OD_CONFIG_END__\\n'"
  );
  return {
    project,
    configFiles,
    command: lines.join("\n")
  };
}

function composeMarkerValue(line, key) {
  const prefix = `__OD_${key}__=`;
  return String(line || "").startsWith(prefix)
    ? String(line).slice(prefix.length)
    : null;
}

function normalizeComposeNonNegativeInteger(value, maximum, label) {
  const raw = String(value ?? "").trim();
  if (!/^\d{1,12}$/.test(raw)) {
    throw new Error(`${label}无效`);
  }
  const numeric = Number(raw);
  if (!Number.isSafeInteger(numeric) || numeric > maximum) {
    throw new Error(`${label}超过安全上限`);
  }
  return numeric;
}

function normalizeComposeOwner(value) {
  const owner = String(value || "").trim();
  if (!/^\d{1,10}:\d{1,10}$/.test(owner)) {
    throw new Error("Compose 配置文件所有者格式无效");
  }
  return owner;
}

function decodeStrictBase64(value, label = "Base64 数据") {
  const encoded = String(value || "");
  if (!/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(encoded)) {
    throw new Error(`${label}格式无效`);
  }
  const buffer = Buffer.from(encoded, "base64");
  if (buffer.toString("base64") !== encoded) {
    throw new Error(`${label}格式无效`);
  }
  return buffer;
}

function normalizeComposeReadFileRecord(raw = {}) {
  const path = normalizeComposeConfigFiles([raw.path])[0];
  const state = String(raw.state || "");
  if (!["present", "missing"].includes(state)) {
    throw new Error("Compose 配置文件状态无效");
  }
  if (state === "missing") {
    const size = normalizeComposeNonNegativeInteger(
      raw.size,
      COMPOSE_CONFIG_MAX_FILE_BYTES,
      "Compose 配置文件大小"
    );
    if (size !== 0 ||
        String(raw.mode || "") !== "" ||
        String(raw.owner || "") !== "" ||
        String(raw.sha256 || "") !== "" ||
        String(raw.base64 || "") !== "") {
      throw new Error("缺失的 Compose 配置文件元数据无效");
    }
    return {
      path,
      state,
      exists: false,
      sizeBytes: 0,
      bytes: 0,
      mode: "",
      owner: "",
      sha256: "",
      content: "",
      data: null
    };
  }
  const sizeBytes = normalizeComposeNonNegativeInteger(
    raw.size,
    COMPOSE_CONFIG_MAX_FILE_BYTES,
    "Compose 配置文件大小"
  );
  const mode = String(raw.mode || "");
  if (!/^[0-7]{3,4}$/.test(mode)) {
    throw new Error("Compose 配置文件权限格式无效");
  }
  const owner = normalizeComposeOwner(raw.owner);
  const sha256 = String(raw.sha256 || "").toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(sha256)) {
    throw new Error("Compose 配置文件哈希格式无效");
  }
  const data = decodeStrictBase64(raw.base64, "Compose 配置文件内容");
  if (data.length !== sizeBytes) {
    throw new Error("Compose 配置文件大小与内容不一致");
  }
  const actualHash = crypto.createHash("sha256").update(data).digest("hex");
  if (actualHash !== sha256) {
    throw new Error("Compose 配置文件哈希校验失败");
  }
  const content = data.toString("utf8");
  return {
    path,
    state,
    exists: true,
    sizeBytes,
    bytes: sizeBytes,
    mode,
    owner,
    sha256,
    content,
    data
  };
}

function parseComposeConfigRead(stdout, options = {}) {
  const rawLines = String(stdout ?? "").replace(/\r/g, "").split("\n");
  const startIndex = rawLines.indexOf("__OD_COMPOSE_CONFIG_READ__");
  if (startIndex < 0) {
    throw new Error("Compose 配置读取结果格式无效");
  }
  let project = "";
  let fileCount = null;
  let totalBytes = null;
  let ended = false;
  let current = null;
  const rawFiles = [];
  for (const line of rawLines.slice(startIndex + 1)) {
    if (line === "__OD_CONFIG_END__") {
      ended = true;
      break;
    }
    const value = composeMarkerValue(line, "PROJECT");
    if (value !== null) {
      project = value;
      continue;
    }
    const countValue = composeMarkerValue(line, "FILE_COUNT");
    if (countValue !== null) {
      fileCount = normalizeComposeNonNegativeInteger(
        countValue,
        COMPOSE_CONFIG_MAX_FILES,
        "Compose 配置文件数量"
      );
      continue;
    }
    const totalValue = composeMarkerValue(line, "TOTAL_BYTES");
    if (totalValue !== null) {
      totalBytes = normalizeComposeNonNegativeInteger(
        totalValue,
        COMPOSE_CONFIG_MAX_TOTAL_BYTES,
        "Compose 配置总大小"
      );
      continue;
    }
    const begin = composeMarkerValue(line, "FILE_BEGIN");
    if (begin !== null) {
      if (current) throw new Error("Compose 配置读取文件边界无效");
      current = {
        index: normalizeComposeNonNegativeInteger(begin, COMPOSE_CONFIG_MAX_FILES - 1, "配置文件序号")
      };
      continue;
    }
    if (current) {
      const path = composeMarkerValue(line, "FILE_PATH");
      if (path !== null) {
        current.path = path;
        continue;
      }
      const state = composeMarkerValue(line, "FILE_STATE");
      if (state !== null) {
        current.state = state;
        continue;
      }
      const size = composeMarkerValue(line, "FILE_SIZE");
      if (size !== null) {
        current.size = size;
        continue;
      }
      const mode = composeMarkerValue(line, "FILE_MODE");
      if (mode !== null) {
        current.mode = mode;
        continue;
      }
      const owner = composeMarkerValue(line, "FILE_OWNER");
      if (owner !== null) {
        current.owner = owner;
        continue;
      }
      const hash = composeMarkerValue(line, "FILE_SHA256");
      if (hash !== null) {
        current.sha256 = hash;
        continue;
      }
      const base64 = composeMarkerValue(line, "FILE_BASE64");
      if (base64 !== null) {
        current.base64 = base64;
        continue;
      }
      const end = composeMarkerValue(line, "FILE_END");
      if (end !== null) {
        const endIndex = normalizeComposeNonNegativeInteger(
          end,
          COMPOSE_CONFIG_MAX_FILES - 1,
          "配置文件序号"
        );
        if (endIndex !== current.index) {
          throw new Error("Compose 配置读取文件结束标记无效");
        }
        rawFiles.push(current);
        current = null;
      }
    }
  }
  if (!ended || current) {
    throw new Error("Compose 配置读取结果不完整");
  }
  const normalizedProject = normalizeComposeProject(project);
  if (options.project && normalizedProject !== normalizeComposeProject(options.project)) {
    throw new Error("Compose 配置读取结果与项目不匹配");
  }
  if (fileCount === null || fileCount < 1 || fileCount > COMPOSE_CONFIG_MAX_FILES) {
    throw new Error("Compose 配置读取文件数量无效");
  }
  if (rawFiles.length !== fileCount) {
    throw new Error("Compose 配置读取文件数量不一致");
  }
  const expectedFiles = options.configFiles !== undefined
    ? normalizeComposeConfigFiles(options.configFiles)
    : null;
  const files = rawFiles
    .sort((left, right) => left.index - right.index)
    .map((file, index) => {
      if (file.index !== index) {
        throw new Error("Compose 配置读取文件序号不连续");
      }
      const record = normalizeComposeReadFileRecord(file);
      if (expectedFiles && record.path !== expectedFiles[index]) {
        throw new Error("Compose 配置读取路径与请求不匹配");
      }
      return record;
    });
  const calculatedTotal = files.reduce((total, file) => total + file.sizeBytes, 0);
  if (totalBytes === null || totalBytes !== calculatedTotal) {
    throw new Error("Compose 配置总大小校验失败");
  }
  if (calculatedTotal > COMPOSE_CONFIG_MAX_TOTAL_BYTES) {
    throw new Error("Compose 配置总大小超过安全上限");
  }
  return {
    ok: true,
    project: normalizedProject,
    files: files.map(({ data: _data, ...file }) => file),
    totalBytes: calculatedTotal,
    truncated: false
  };
}

function parseComposeSnapshotManifestText(text, options = {}) {
  const raw = String(text ?? "");
  const lines = (raw.endsWith("\n") ? raw.slice(0, -1) : raw).split("\n");
  const fields = {};
  for (const line of lines) {
    const separator = line.indexOf("=");
    if (separator <= 0) throw new Error("Compose 快照清单格式无效");
    const key = line.slice(0, separator);
    if (Object.prototype.hasOwnProperty.call(fields, key)) {
      throw new Error("Compose 快照清单包含重复字段");
    }
    fields[key] = line.slice(separator + 1);
  }
  if (fields.version !== "1") {
    throw new Error("Compose 快照清单版本不受支持");
  }
  const snapshotId = normalizeComposeSnapshotId(fields.id);
  const project = normalizeComposeProject(fields.project);
  const kind = normalizeComposeSnapshotKind(fields.kind);
  const createdAtSeconds = normalizeComposeNonNegativeInteger(
    fields.createdAt,
    253402300799,
    "Compose 快照创建时间"
  );
  if (createdAtSeconds < 1) {
    throw new Error("Compose 快照创建时间无效");
  }
  const fileCount = normalizeComposeNonNegativeInteger(
    fields.fileCount,
    COMPOSE_CONFIG_MAX_FILES,
    "Compose 快照文件数量"
  );
  if (fileCount < 1) throw new Error("Compose 快照文件数量无效");
  let configFiles = [];
  if (fields.configPaths) {
    const decodedPaths = decodeStrictBase64(
      fields.configPaths,
      "Compose 快照配置路径"
    ).toString("utf8");
    configFiles = normalizeComposeConfigFiles(decodedPaths.split("\n"));
    if (configFiles.length !== fileCount) {
      throw new Error("Compose 快照配置路径数量不一致");
    }
  }
  const totalBytes = normalizeComposeNonNegativeInteger(
    fields.totalBytes,
    COMPOSE_CONFIG_MAX_TOTAL_BYTES,
    "Compose 快照总大小"
  );
  if (options.project && project !== normalizeComposeProject(options.project)) {
    throw new Error("Compose 快照与项目不匹配");
  }
  if (options.snapshotId && snapshotId !== normalizeComposeSnapshotId(options.snapshotId)) {
    throw new Error("Compose 快照清单与标识不匹配");
  }
  return {
    snapshotId,
    project,
    kind,
    createdAt: createdAtSeconds * 1000,
    createdAtSeconds,
    fileCount,
    configFiles,
    totalBytes
  };
}

function parseComposeSnapshotMetaText(text) {
  const raw = String(text ?? "");
  const lines = (raw.endsWith("\n") ? raw.slice(0, -1) : raw).split("\n");
  if (lines.length !== 6) {
    throw new Error("Compose 快照文件元数据格式无效");
  }
  const [pathValue, state, size, mode, owner, sha256] = lines;
  const path = normalizeComposeConfigFiles([pathValue])[0];
  if (!["present", "missing"].includes(state)) {
    throw new Error("Compose 快照文件状态无效");
  }
  const sizeBytes = normalizeComposeNonNegativeInteger(
    size,
    COMPOSE_CONFIG_MAX_FILE_BYTES,
    "Compose 快照文件大小"
  );
  if (state === "missing") {
    if (sizeBytes !== 0 || mode !== "" || owner !== "" || sha256 !== "") {
      throw new Error("Compose 快照缺失文件元数据无效");
    }
    return {
      path,
      state,
      exists: false,
      sizeBytes: 0,
      mode: "",
      owner: "",
      sha256: ""
    };
  }
  if (!/^[0-7]{3,4}$/.test(mode)) {
    throw new Error("Compose 快照文件权限格式无效");
  }
  const normalizedOwner = normalizeComposeOwner(owner);
  if (!/^[0-9a-f]{64}$/.test(sha256)) {
    throw new Error("Compose 快照文件哈希格式无效");
  }
  return {
    path,
    state,
    exists: true,
    sizeBytes,
    mode,
    owner: normalizedOwner,
    sha256
  };
}

function composeSnapshotContentHash(files = []) {
  const canonical = files.map((file) =>
    [
      file.path,
      file.state,
      file.mode,
      file.owner,
      file.sha256
    ].join("\u0000")
  ).join("\n");
  return crypto.createHash("sha256").update(canonical, "utf8").digest("hex");
}

function createComposeSnapshotRecord(manifest, files) {
  const hash = composeSnapshotContentHash(files);
  return {
    ok: true,
    id: manifest.snapshotId,
    snapshotId: manifest.snapshotId,
    project: manifest.project,
    kind: manifest.kind,
    createdAt: manifest.createdAt,
    createdAtSeconds: manifest.createdAtSeconds,
    fileCount: manifest.fileCount,
    totalBytes: manifest.totalBytes,
    configFiles: manifest.configFiles.length
      ? manifest.configFiles
      : files.map((file) => file.path).sort(),
    sizeBytes: manifest.totalBytes,
    hash,
    contentHash: hash,
    files
  };
}

function parseComposeSnapshotMetadataBlock(block, options = {}) {
  const manifestText = decodeStrictBase64(
    block.manifestBase64,
    "Compose 快照清单"
  ).toString("utf8");
  const manifest = parseComposeSnapshotManifestText(manifestText, options);
  const metaByIndex = new Map();
  for (const entry of block.metaEntries || []) {
    const separator = entry.indexOf(":");
    if (separator <= 0) throw new Error("Compose 快照文件元数据索引无效");
    const index = normalizeComposeNonNegativeInteger(
      entry.slice(0, separator),
      COMPOSE_CONFIG_MAX_FILES - 1,
      "Compose 快照文件序号"
    );
    if (metaByIndex.has(index)) {
      throw new Error("Compose 快照文件元数据重复");
    }
    metaByIndex.set(index, entry.slice(separator + 1));
  }
  if (metaByIndex.size !== manifest.fileCount) {
    throw new Error("Compose 快照文件元数据数量不一致");
  }
  const files = [];
  for (let index = 0; index < manifest.fileCount; index += 1) {
    if (!metaByIndex.has(index)) {
      throw new Error("Compose 快照文件元数据序号不连续");
    }
    const metaText = decodeStrictBase64(
      metaByIndex.get(index),
      "Compose 快照文件元数据"
    ).toString("utf8");
    files.push(parseComposeSnapshotMetaText(metaText));
  }
  const paths = new Set();
  for (const file of files) {
    if (paths.has(file.path)) {
      throw new Error("Compose 快照包含重复配置文件路径");
    }
    paths.add(file.path);
  }
  const calculatedTotal = files.reduce((total, file) => total + file.sizeBytes, 0);
  if (calculatedTotal !== manifest.totalBytes) {
    throw new Error("Compose 快照总大小校验失败");
  }
  if (manifest.configFiles.length) {
    const metaPaths = new Set(files.map((file) => file.path));
    if (manifest.configFiles.length !== metaPaths.size ||
        manifest.configFiles.some((path) => !metaPaths.has(path))) {
      throw new Error("Compose 快照配置路径与文件元数据不一致");
    }
  }
  return {
    manifest,
    files,
    snapshot: createComposeSnapshotRecord(manifest, files)
  };
}

function buildComposeSnapshotCreateCommand(input = {}) {
  const project = normalizeComposeProject(input.project);
  const configFiles = normalizeComposeConfigFiles(input.configFiles);
  const configPathsBase64 = Buffer.from(
    [...configFiles].sort().join("\n"),
    "utf8"
  ).toString("base64");
  const snapshotId = input.snapshotId
    ? normalizeComposeSnapshotId(input.snapshotId)
    : createComposeSnapshotId();
  const kind = normalizeComposeSnapshotKind(input.kind || "manual");
  const baseDirectory = "/var/lib/orbitdesk";
  const projectDirectory = `${COMPOSE_SNAPSHOT_ROOT}/${project}`;
  const snapshotDirectory = `${projectDirectory}/${snapshotId}`;
  const workDirectory = `${projectDirectory}/.tmp-${snapshotId}`;
  const lines = [
    "set -e",
    "umask 077",
    ...composeShellHelpers(),
    "command -v base64 >/dev/null 2>&1 || compose_fail 'Base64 tool is unavailable'",
    `base=${shellSingleQuote(baseDirectory)}`,
    `root=${shellSingleQuote(COMPOSE_SNAPSHOT_ROOT)}`,
    `project_dir=${shellSingleQuote(projectDirectory)}`,
    `snapshot_dir=${shellSingleQuote(snapshotDirectory)}`,
    `work=${shellSingleQuote(workDirectory)}`,
    "if [ -L \"$base\" ] || [ -L \"$root\" ] || [ -L \"$project_dir\" ]; then compose_fail '快照目录包含符号链接'; fi",
    "if [ -e \"$base\" ] && [ ! -d \"$base\" ]; then compose_fail '受控基础目录不是目录'; fi",
    "if [ -e \"$root\" ] && [ ! -d \"$root\" ]; then compose_fail '快照根目录不是目录'; fi",
    "if [ -e \"$project_dir\" ] && [ ! -d \"$project_dir\" ]; then compose_fail '项目快照目录不是目录'; fi",
    "mkdir -p \"$base\" \"$root\" \"$project_dir\" || compose_fail '无法创建受控快照目录'",
    "chmod 700 \"$root\" \"$project_dir\" || compose_fail '无法设置快照目录权限'",
    "existing_snapshots=0",
    "for existing in \"$project_dir\"/cs-*; do [ -d \"$existing\" ] && [ ! -L \"$existing\" ] && existing_snapshots=$((existing_snapshots + 1)); done",
    `if [ "$existing_snapshots" -ge ${COMPOSE_SNAPSHOT_MAX_COUNT} ]; then compose_fail 'Compose 快照数量已达到 100 个上限，请先清理旧快照'; fi`,
    "if [ -e \"$snapshot_dir\" ] || [ -L \"$snapshot_dir\" ] || [ -e \"$work\" ] || [ -L \"$work\" ]; then compose_fail '快照标识已存在'; fi",
    "mkdir \"$work\" || compose_fail '无法创建快照工作目录'",
    "chmod 700 \"$work\" || compose_fail '无法设置快照工作目录权限'",
    "cleanup_snapshot() { rm -rf \"$work\"; }",
    "trap cleanup_snapshot 0 1 2 15",
    "total=0",
    "add_snapshot_file() {",
    "  idx=$1",
    "  source=$2",
    "  orbit_safe_compose_path \"$source\" || compose_fail 'Compose 配置路径或其父目录包含符号链接';",
    "  if [ -L \"$source\" ]; then compose_fail 'Compose 配置文件不能是符号链接'; fi",
    "  if [ ! -f \"$source\" ]; then compose_fail 'Compose 配置文件不存在或不是普通文件'; fi",
    "  source_size=$(orbit_file_size \"$source\") || compose_fail '无法读取 Compose 配置文件大小'",
    `  if [ "$source_size" -gt ${COMPOSE_CONFIG_MAX_FILE_BYTES} ]; then compose_fail 'Compose 配置文件超过单文件安全上限'; fi`,
    `  if [ "$((total + source_size))" -gt ${COMPOSE_CONFIG_MAX_TOTAL_BYTES} ]; then compose_fail 'Compose 配置总大小超过安全上限'; fi`,
    "  cp -a \"$source\" \"$work/content-$idx\" || compose_fail '无法复制 Compose 配置文件'",
    "  snapshot_file=\"$work/content-$idx\"",
    "  size=$(orbit_file_size \"$snapshot_file\") || compose_fail '无法读取 Compose 配置文件大小'",
    `  if [ "$size" -gt ${COMPOSE_CONFIG_MAX_FILE_BYTES} ]; then compose_fail 'Compose 配置文件超过单文件安全上限'; fi`,
    "  total=$((total + size))",
    `  if [ "$total" -gt ${COMPOSE_CONFIG_MAX_TOTAL_BYTES} ]; then compose_fail 'Compose 配置总大小超过安全上限'; fi`,
    "  mode=$(orbit_file_mode \"$snapshot_file\") || compose_fail '无法读取 Compose 配置文件权限'",
    "  owner=$(orbit_file_owner \"$snapshot_file\") || compose_fail '无法读取 Compose 配置文件所有者'",
    "  hash=$(orbit_hash_file \"$snapshot_file\") || compose_fail '无法计算 Compose 配置文件哈希'",
    "  if [ \"${#hash}\" -ne 64 ]; then compose_fail 'Compose 配置文件哈希无效'; fi",
    "  case \"$hash\" in *[!0-9a-f]*) compose_fail 'Compose 配置文件哈希无效' ;; esac",
    "  chmod 600 \"$work/content-$idx\" || compose_fail '无法设置快照文件权限'",
    "  printf '%s\\n' \"$source\" 'present' \"$size\" \"$mode\" \"$owner\" \"$hash\" > \"$work/meta-$idx\" || compose_fail '无法写入快照元数据'",
    "  chmod 600 \"$work/meta-$idx\" || compose_fail '无法设置快照元数据权限'",
    "}"
  ];
  configFiles.forEach((file, index) => {
    lines.push(`add_snapshot_file ${index} ${shellSingleQuote(file)}`);
  });
  lines.push(
    "created_at=$(date +%s) || compose_fail '无法读取快照创建时间'",
    "case \"$created_at\" in ''|*[!0-9]*) compose_fail '快照创建时间无效' ;; esac",
    "{",
    "  printf 'version=1\\n'",
    `  printf 'id=%s\\n' ${shellSingleQuote(snapshotId)}`,
    `  printf 'project=%s\\n' ${shellSingleQuote(project)}`,
    `  printf 'kind=%s\\n' ${shellSingleQuote(kind)}`,
    "  printf 'createdAt=%s\\n' \"$created_at\"",
    `  printf 'fileCount=%s\\n' '${configFiles.length}'`,
    `  printf 'configPaths=%s\\n' ${shellSingleQuote(configPathsBase64)}`,
    "  printf 'totalBytes=%s\\n' \"$total\"",
    "} > \"$work/manifest\" || compose_fail '无法写入快照清单'",
    "chmod 600 \"$work/manifest\" || compose_fail '无法设置快照清单权限'",
    "chmod 700 \"$work\" || compose_fail '无法设置快照目录权限'",
    "mv \"$work\" \"$snapshot_dir\" || compose_fail '无法原子提交快照'",
    "trap - 0 1 2 15",
    "printf '__OD_COMPOSE_SNAPSHOT_CREATE__\\n'",
    `printf '__OD_SNAPSHOT_ID__=%s\\n' ${shellSingleQuote(snapshotId)}`,
    "printf '__OD_MANIFEST_B64__='; base64 < \"$snapshot_dir/manifest\" | tr -d '\\r\\n'; printf '\\n'",
    "for meta in \"$snapshot_dir\"/meta-*; do",
    "  idx=${meta##*/}",
    "  idx=${idx#meta-}",
    "  printf '__OD_META_B64__=%s:' \"$idx\"; base64 < \"$meta\" | tr -d '\\r\\n'; printf '\\n'",
    "done",
    "printf '__OD_SNAPSHOT_END__\\n'"
  );
  return {
    project,
    configFiles,
    snapshotId,
    kind,
    snapshotDirectory,
    command: lines.join("\n")
  };
}

function parseComposeSnapshotCreate(stdout, options = {}) {
  const rawLines = String(stdout ?? "").replace(/\r/g, "").split("\n");
  const startIndex = rawLines.indexOf("__OD_COMPOSE_SNAPSHOT_CREATE__");
  if (startIndex < 0) {
    throw new Error("Compose 快照创建结果格式无效");
  }
  let expectedId = options.snapshotId ? normalizeComposeSnapshotId(options.snapshotId) : "";
  let manifestBase64 = "";
  const metaEntries = [];
  let ended = false;
  for (const line of rawLines.slice(startIndex + 1)) {
    if (line === "__OD_SNAPSHOT_END__") {
      ended = true;
      break;
    }
    const idMarker = composeMarkerValue(line, "SNAPSHOT_ID");
    if (idMarker !== null) {
      expectedId = normalizeComposeSnapshotId(idMarker);
      continue;
    }
    const manifest = composeMarkerValue(line, "MANIFEST_B64");
    if (manifest !== null) {
      manifestBase64 = manifest;
      continue;
    }
    const meta = composeMarkerValue(line, "META_B64");
    if (meta !== null) {
      metaEntries.push(meta);
    }
  }
  if (!ended || !manifestBase64 || !metaEntries.length) {
    throw new Error("Compose 快照创建结果不完整");
  }
  const parsed = parseComposeSnapshotMetadataBlock(
    { manifestBase64, metaEntries },
    {
      project: options.project,
      snapshotId: expectedId || options.snapshotId
    }
  );
  if (expectedId && parsed.manifest.snapshotId !== expectedId) {
    throw new Error("Compose 快照创建标识不匹配");
  }
  return {
    ok: true,
    snapshotId: parsed.manifest.snapshotId,
    snapshot: parsed.snapshot
  };
}

function buildComposeSnapshotListCommand(input = {}) {
  const project = normalizeComposeProject(input.project);
  const baseDirectory = "/var/lib/orbitdesk";
  const projectDirectory = `${COMPOSE_SNAPSHOT_ROOT}/${project}`;
  const lines = [
    "set -e",
    "umask 077",
    ...composeShellHelpers(),
    "command -v base64 >/dev/null 2>&1 || compose_fail 'Base64 tool is unavailable'",
    `base=${shellSingleQuote(baseDirectory)}`,
    `root=${shellSingleQuote(COMPOSE_SNAPSHOT_ROOT)}`,
    `project_dir=${shellSingleQuote(projectDirectory)}`,
    "printf '__OD_COMPOSE_SNAPSHOT_LIST__\\n'",
    `printf '__OD_PROJECT__=%s\\n' ${shellSingleQuote(project)}`,
    "if [ -L \"$base\" ] || [ -L \"$root\" ] || [ -L \"$project_dir\" ]; then compose_fail '快照目录包含符号链接'; fi",
    "if [ -e \"$base\" ] && [ ! -d \"$base\" ]; then compose_fail '受控基础目录不是目录'; fi",
    "if [ -e \"$root\" ] && [ ! -d \"$root\" ]; then compose_fail '快照根目录不是目录'; fi",
    "if [ -e \"$project_dir\" ] && [ ! -d \"$project_dir\" ]; then compose_fail '项目快照目录不是目录'; fi",
    "if [ -d \"$project_dir\" ]; then",
    "  emit_snapshot_dir() {",
    "    dir=$1",
    "    [ -d \"$dir\" ] || return 0",
    "    [ -L \"$dir\" ] && return 0",
    "    id=${dir##*/}",
    "    manifest=\"$dir/manifest\"",
    "    [ -f \"$manifest\" ] || return 0",
    "    [ -L \"$manifest\" ] && return 0",
    "    printf '__OD_SNAPSHOT_BEGIN__=%s\\n' \"$id\"",
    "    printf '__OD_MANIFEST_B64__='; base64 < \"$manifest\" | tr -d '\\r\\n'; printf '\\n'",
    "    for meta in \"$dir\"/meta-*; do",
    "      [ -f \"$meta\" ] || continue",
    "      [ -L \"$meta\" ] && continue",
    "      idx=${meta##*/}",
    "      idx=${idx#meta-}",
    "      printf '__OD_META_B64__=%s:' \"$idx\"; base64 < \"$meta\" | tr -d '\\r\\n'; printf '\\n'",
    "    done",
    "    printf '__OD_SNAPSHOT_END__\\n'",
    "  }",
    "  total=0",
    "  for dir in \"$project_dir\"/cs-*; do [ -d \"$dir\" ] && [ ! -L \"$dir\" ] && total=$((total + 1)); done",
    `  skip=$((total - ${COMPOSE_SNAPSHOT_MAX_COUNT}))`,
    "  [ \"$skip\" -gt 0 ] || skip=0",
    "  index=0",
    "  for dir in \"$project_dir\"/cs-*; do",
    "    index=$((index + 1))",
    "    [ \"$index\" -gt \"$skip\" ] || continue",
    "    emit_snapshot_dir \"$dir\"",
    "  done",
    "fi",
    "printf '__OD_LIST_END__\\n'"
  ];
  return {
    project,
    projectDirectory,
    command: lines.join("\n")
  };
}

function parseComposeSnapshotList(stdout, options = {}) {
  const rawLines = String(stdout ?? "").replace(/\r/g, "").split("\n");
  const startIndex = rawLines.indexOf("__OD_COMPOSE_SNAPSHOT_LIST__");
  if (startIndex < 0) {
    throw new Error("Compose 快照列表格式无效");
  }
  let project = "";
  let ended = false;
  let current = null;
  const blocks = [];
  for (const line of rawLines.slice(startIndex + 1)) {
    if (line === "__OD_LIST_END__") {
      ended = true;
      break;
    }
    const projectMarker = composeMarkerValue(line, "PROJECT");
    if (projectMarker !== null) {
      project = projectMarker;
      continue;
    }
    const begin = composeMarkerValue(line, "SNAPSHOT_BEGIN");
    if (begin !== null) {
      if (current) throw new Error("Compose 快照列表边界无效");
      current = {
        id: begin,
        manifestBase64: "",
        metaEntries: []
      };
      continue;
    }
    if (current) {
      const manifest = composeMarkerValue(line, "MANIFEST_B64");
      if (manifest !== null) {
        current.manifestBase64 = manifest;
        continue;
      }
      const meta = composeMarkerValue(line, "META_B64");
      if (meta !== null) {
        current.metaEntries.push(meta);
        continue;
      }
      if (line === "__OD_SNAPSHOT_END__") {
        blocks.push(current);
        current = null;
      }
    }
  }
  if (!ended || current) {
    throw new Error("Compose 快照列表结果不完整");
  }
  const normalizedProject = normalizeComposeProject(project);
  if (options.project && normalizedProject !== normalizeComposeProject(options.project)) {
    throw new Error("Compose 快照列表与项目不匹配");
  }
  const snapshots = [];
  const seen = new Set();
  for (const block of blocks) {
    try {
      const snapshotId = normalizeComposeSnapshotId(block.id);
      const parsed = parseComposeSnapshotMetadataBlock(
        {
          manifestBase64: block.manifestBase64,
          metaEntries: block.metaEntries
        },
        { project: normalizedProject, snapshotId }
      );
      if (seen.has(snapshotId)) continue;
      seen.add(snapshotId);
      snapshots.push(parsed.snapshot);
    } catch {
      // Ignore malformed or foreign entries in the server-owned snapshot directory.
    }
  }
  snapshots.sort((left, right) =>
    right.createdAt - left.createdAt ||
    right.snapshotId.localeCompare(left.snapshotId)
  );
  const limited = snapshots.slice(0, COMPOSE_SNAPSHOT_MAX_COUNT);
  return {
    ok: true,
    project: normalizedProject,
    snapshots: limited,
    total: limited.length,
    empty: limited.length === 0
  };
}

function buildComposeSnapshotReadCommand(input = {}) {
  const project = normalizeComposeProject(input.project);
  const snapshotId = normalizeComposeSnapshotId(input.snapshotId);
  const baseDirectory = "/var/lib/orbitdesk";
  const projectDirectory = `${COMPOSE_SNAPSHOT_ROOT}/${project}`;
  const snapshotDirectory = `${projectDirectory}/${snapshotId}`;
  const lines = [
    "set -e",
    "umask 077",
    ...composeShellHelpers(),
    "command -v base64 >/dev/null 2>&1 || compose_fail 'Base64 tool is unavailable'",
    `base=${shellSingleQuote(baseDirectory)}`,
    `root=${shellSingleQuote(COMPOSE_SNAPSHOT_ROOT)}`,
    `project_dir=${shellSingleQuote(projectDirectory)}`,
    `snapshot_dir=${shellSingleQuote(snapshotDirectory)}`,
    "if [ -L \"$base\" ] || [ -L \"$root\" ] || [ -L \"$project_dir\" ] || [ -L \"$snapshot_dir\" ]; then compose_fail '快照目录包含符号链接'; fi",
    "if [ ! -d \"$snapshot_dir\" ]; then compose_fail 'Compose 快照不存在'; fi",
    "manifest=\"$snapshot_dir/manifest\"",
    "if [ -L \"$manifest\" ] || [ ! -f \"$manifest\" ]; then compose_fail 'Compose 快照清单不存在或不安全'; fi",
    "printf '__OD_COMPOSE_SNAPSHOT_READ__\\n'",
    "printf '__OD_MANIFEST_B64__='; base64 < \"$manifest\" | tr -d '\\r\\n'; printf '\\n'",
    "for meta in \"$snapshot_dir\"/meta-*; do",
    "  [ -f \"$meta\" ] || compose_fail 'Compose 快照元数据缺失'",
    "  [ -L \"$meta\" ] && compose_fail 'Compose 快照元数据不能是符号链接'",
    "  idx=${meta##*/}",
    "  idx=${idx#meta-}",
    "  printf '__OD_META_B64__=%s:' \"$idx\"; base64 < \"$meta\" | tr -d '\\r\\n'; printf '\\n'",
    "  state=$(awk 'NR==2 { print; exit }' \"$meta\")",
    "  if [ \"$state\" = 'present' ]; then",
    "    content=\"$snapshot_dir/content-$idx\"",
    "    if [ -L \"$content\" ] || [ ! -f \"$content\" ]; then compose_fail 'Compose 快照内容缺失或不安全'; fi",
    "    printf '__OD_CONTENT_B64__=%s:' \"$idx\"; base64 < \"$content\" | tr -d '\\r\\n'; printf '\\n'",
    "  elif [ \"$state\" = 'missing' ]; then",
    "    printf '__OD_CONTENT_B64__=%s:\\n' \"$idx\"",
    "  else",
    "    compose_fail 'Compose 快照文件状态无效'",
    "  fi",
    "done",
    "printf '__OD_SNAPSHOT_READ_END__\\n'"
  ];
  return {
    project,
    snapshotId,
    snapshotDirectory,
    command: lines.join("\n")
  };
}

function parseComposeSnapshotRead(stdout, options = {}) {
  const rawLines = String(stdout ?? "").replace(/\r/g, "").split("\n");
  const startIndex = rawLines.indexOf("__OD_COMPOSE_SNAPSHOT_READ__");
  if (startIndex < 0) {
    throw new Error("Compose 快照内容格式无效");
  }
  let manifestBase64 = "";
  let ended = false;
  const metaEntries = [];
  const contentByIndex = new Map();
  for (const line of rawLines.slice(startIndex + 1)) {
    if (line === "__OD_SNAPSHOT_READ_END__") {
      ended = true;
      break;
    }
    const manifest = composeMarkerValue(line, "MANIFEST_B64");
    if (manifest !== null) {
      manifestBase64 = manifest;
      continue;
    }
    const meta = composeMarkerValue(line, "META_B64");
    if (meta !== null) {
      metaEntries.push(meta);
      continue;
    }
    const content = composeMarkerValue(line, "CONTENT_B64");
    if (content !== null) {
      const separator = content.indexOf(":");
      if (separator <= 0) throw new Error("Compose 快照内容索引无效");
      const index = normalizeComposeNonNegativeInteger(
        content.slice(0, separator),
        COMPOSE_CONFIG_MAX_FILES - 1,
        "Compose 快照文件序号"
      );
      if (contentByIndex.has(index)) {
        throw new Error("Compose 快照内容重复");
      }
      contentByIndex.set(index, content.slice(separator + 1));
    }
  }
  if (!ended || !manifestBase64 || !metaEntries.length) {
    throw new Error("Compose 快照内容结果不完整");
  }
  const parsed = parseComposeSnapshotMetadataBlock(
    { manifestBase64, metaEntries },
    {
      project: options.project,
      snapshotId: options.snapshotId
    }
  );
  if (contentByIndex.size !== parsed.files.length) {
    throw new Error("Compose 快照内容数量不一致");
  }
  const files = parsed.files.map((file, index) => {
    if (!contentByIndex.has(index)) {
      throw new Error("Compose 快照内容序号不连续");
    }
    const data = decodeStrictBase64(
      contentByIndex.get(index),
      "Compose 快照文件内容"
    );
    if (file.state === "missing") {
      if (data.length !== 0) throw new Error("Compose 快照缺失文件包含内容");
      return {
        ...file,
        bytes: 0,
        content: ""
      };
    }
    if (data.length !== file.sizeBytes) {
      throw new Error("Compose 快照文件大小与内容不一致");
    }
    const actualHash = crypto.createHash("sha256").update(data).digest("hex");
    if (actualHash !== file.sha256) {
      throw new Error("Compose 快照文件哈希校验失败");
    }
    return {
      ...file,
      bytes: data.length,
      content: data.toString("utf8")
    };
  });
  return {
    ok: true,
    project: parsed.manifest.project,
    snapshotId: parsed.manifest.snapshotId,
    snapshot: parsed.snapshot,
    files,
    truncated: false
  };
}

function sanitizeComposeDiffLine(value) {
  return String(value ?? "")
    .replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, "")
    .replace(/\u001b\][^\u0007]*(?:\u0007|\u001b\\)/g, "")
    .replace(/\t/g, "    ")
    .replace(/[\u0000-\u001f\u007f-\u009f\u200e\u200f\u202a-\u202e\u2066-\u2069]/g, "");
}

function composeDisplayLines(content) {
  const text = String(content ?? "");
  if (!text) return [];
  const hasTrailingNewline = text.endsWith("\n");
  const parts = text.split("\n");
  if (hasTrailingNewline) parts.pop();
  return parts.map((line, index) => ({
    text: sanitizeComposeDiffLine(line.endsWith("\r") ? line.slice(0, -1) : line),
    noNewline: !hasTrailingNewline && index === parts.length - 1
  }));
}

function composeDisplayLinesEqual(left, right) {
  return left.text === right.text && left.noNewline === right.noNewline;
}

function buildComposeLineOperations(beforeText, afterText) {
  const before = composeDisplayLines(beforeText);
  const after = composeDisplayLines(afterText);
  let prefix = 0;
  while (prefix < before.length &&
         prefix < after.length &&
         composeDisplayLinesEqual(before[prefix], after[prefix])) {
    prefix += 1;
  }
  let suffix = 0;
  while (suffix < before.length - prefix &&
         suffix < after.length - prefix &&
         composeDisplayLinesEqual(
           before[before.length - 1 - suffix],
           after[after.length - 1 - suffix]
         )) {
    suffix += 1;
  }
  const middleBefore = before.slice(prefix, before.length - suffix);
  const middleAfter = after.slice(prefix, after.length - suffix);
  const operations = before.slice(0, prefix).map((line) => ({ type: " ", line }));
  let boundedFallback = false;
  if (!middleBefore.length) {
    for (const line of middleAfter) operations.push({ type: "+", line });
  } else if (!middleAfter.length) {
    for (const line of middleBefore) operations.push({ type: "-", line });
  } else if (middleBefore.length * middleAfter.length <= 900000) {
    const rows = middleBefore.length + 1;
    const columns = middleAfter.length + 1;
    const table = new Uint32Array(rows * columns);
    for (let row = middleBefore.length - 1; row >= 0; row -= 1) {
      for (let column = middleAfter.length - 1; column >= 0; column -= 1) {
        const offset = row * columns + column;
        table[offset] = composeDisplayLinesEqual(
          middleBefore[row],
          middleAfter[column]
        )
          ? 1 + table[(row + 1) * columns + column + 1]
          : Math.max(
              table[(row + 1) * columns + column],
              table[row * columns + column + 1]
            );
      }
    }
    let row = 0;
    let column = 0;
    while (row < middleBefore.length && column < middleAfter.length) {
      if (composeDisplayLinesEqual(middleBefore[row], middleAfter[column])) {
        operations.push({ type: " ", line: middleBefore[row] });
        row += 1;
        column += 1;
      } else if (table[(row + 1) * columns + column] >=
                 table[row * columns + column + 1]) {
        operations.push({ type: "-", line: middleBefore[row] });
        row += 1;
      } else {
        operations.push({ type: "+", line: middleAfter[column] });
        column += 1;
      }
    }
    while (row < middleBefore.length) {
      operations.push({ type: "-", line: middleBefore[row] });
      row += 1;
    }
    while (column < middleAfter.length) {
      operations.push({ type: "+", line: middleAfter[column] });
      column += 1;
    }
  } else {
    boundedFallback = true;
    for (const line of middleBefore.slice(0, 240)) {
      operations.push({ type: "-", line });
    }
    for (const line of middleAfter.slice(0, 240)) {
      operations.push({ type: "+", line });
    }
  }
  for (const line of before.slice(before.length - suffix)) {
    operations.push({ type: " ", line });
  }
  return {
    operations,
    sourceTruncated: boundedFallback
  };
}

function truncateUtf8(value, maxBytes) {
  let output = "";
  let bytes = 0;
  for (const character of String(value ?? "")) {
    const characterBytes = Buffer.byteLength(character, "utf8");
    if (bytes + characterBytes > maxBytes) break;
    output += character;
    bytes += characterBytes;
  }
  return output;
}

function limitComposeDiffLines(lines, maxLines, maxBytes) {
  const input = Array.isArray(lines) ? lines.map(String) : String(lines || "").split("\n");
  const fullText = input.join("\n");
  const fullBytes = Buffer.byteLength(fullText, "utf8");
  if (input.length <= maxLines && fullBytes <= maxBytes) {
    return {
      text: fullText,
      lines: input.length,
      bytes: fullBytes,
      truncated: false
    };
  }
  const marker = "... [OrbitDesk diff truncated]";
  const markerBytes = Buffer.byteLength(marker, "utf8");
  const safeMarker = markerBytes <= maxBytes
    ? marker
    : truncateUtf8(marker, maxBytes);
  const safeMarkerBytes = Buffer.byteLength(safeMarker, "utf8");
  const selected = [];
  let bytes = 0;
  const lineBudget = Math.max(0, maxLines - 1);
  const contentByteBudget = Math.max(0, maxBytes - safeMarkerBytes - 1);
  for (let index = 0; index < input.length && selected.length < lineBudget; index += 1) {
    const separator = selected.length ? 1 : 0;
    const remaining = contentByteBudget - bytes - separator;
    if (remaining <= 0) break;
    const line = input[index];
    const lineBytes = Buffer.byteLength(line, "utf8");
    if (lineBytes > remaining) {
      selected.push(truncateUtf8(line, remaining));
      bytes += separator + Buffer.byteLength(selected[selected.length - 1], "utf8");
      break;
    }
    selected.push(line);
    bytes += separator + lineBytes;
  }
  if (selected.length < maxLines) {
    selected.push(safeMarker);
  }
  const text = selected.join("\n");
  return {
    text,
    lines: selected.length,
    bytes: Buffer.byteLength(text, "utf8"),
    truncated: true
  };
}

function formatComposeHunkRange(start, count) {
  return count === 1 ? String(start) : `${start},${count}`;
}

function buildComposeFileUnifiedDiff(file, currentContent, snapshotContent) {
  const { operations, sourceTruncated } = buildComposeLineOperations(
    currentContent,
    snapshotContent
  );
  const notes = [];
  if (file.status === "changed") {
    if (file.currentMode !== file.snapshotMode) {
      notes.push(`# mode: ${file.currentMode || "—"} -> ${file.snapshotMode || "—"}`);
    }
    if (file.currentOwner !== file.snapshotOwner) {
      notes.push(`# owner: ${file.currentOwner || "—"} -> ${file.snapshotOwner || "—"}`);
    }
  }
  if (sourceTruncated) {
    notes.push("# large file: line matching is bounded, showing a truncated preview");
  }
  const firstChange = operations.findIndex((operation) => operation.type !== " ");
  const lastChange = operations.length - 1 - [...operations]
    .reverse()
    .findIndex((operation) => operation.type !== " ");
  const hasLineChanges = firstChange >= 0;
  if (!hasLineChanges && file.status === "changed") {
    notes.push("# content differs only in invisible characters or line endings");
  }
  const lines = [];
  if (file.status === "added") {
    lines.push("--- /dev/null", `+++ b${file.path}`);
  } else if (file.status === "removed") {
    lines.push(`--- a${file.path}`, "+++ /dev/null");
  } else {
    lines.push(`--- a${file.path}`, `+++ b${file.path}`);
  }
  lines.push(...notes);
  if (!hasLineChanges) {
    lines.push(
      file.status === "added"
        ? "@@ -0,0 +1,0 @@"
        : file.status === "removed"
          ? "@@ -1,0 +0,0 @@"
          : "@@ -0,0 +0,0 @@"
    );
    return {
      text: lines.join("\n"),
      sourceTruncated,
      addedLines: 0,
      removedLines: 0
    };
  }
  const context = 3;
  const start = Math.max(0, firstChange - context);
  const end = Math.min(operations.length, lastChange + context + 1);
  const segment = operations.slice(start, end);
  const oldBefore = operations.slice(0, start)
    .filter((operation) => operation.type !== "+").length;
  const newBefore = operations.slice(0, start)
    .filter((operation) => operation.type !== "-").length;
  const oldCount = segment.filter((operation) => operation.type !== "+").length;
  const newCount = segment.filter((operation) => operation.type !== "-").length;
  const oldStart = oldCount === 0 ? oldBefore : oldBefore + 1;
  const newStart = newCount === 0 ? newBefore : newBefore + 1;
  lines.push(
    `@@ -${formatComposeHunkRange(oldStart, oldCount)} +${formatComposeHunkRange(newStart, newCount)} @@`
  );
  let addedLines = 0;
  let removedLines = 0;
  for (const operation of segment) {
    if (operation.type === "+") addedLines += 1;
    if (operation.type === "-") removedLines += 1;
    lines.push(`${operation.type}${operation.line.text}`);
    if (operation.type !== " " && operation.line.noNewline) {
      lines.push("\\ No newline at end of file");
    }
  }
  return {
    text: lines.join("\n"),
    sourceTruncated,
    addedLines,
    removedLines
  };
}

function buildComposeConfigDiff(currentInput, snapshotInput, options = {}) {
  const currentSource = Array.isArray(currentInput)
    ? currentInput
    : (Array.isArray(currentInput?.files) ? currentInput.files : []);
  const snapshotSource = Array.isArray(snapshotInput)
    ? snapshotInput
    : (Array.isArray(snapshotInput?.files)
        ? snapshotInput.files
        : (Array.isArray(snapshotInput?.snapshot?.files) ? snapshotInput.snapshot.files : []));
  const currentMap = new Map();
  for (const entry of currentSource) {
    const path = normalizeComposeConfigFiles([entry?.path])[0];
    const exists = entry?.exists !== false && entry?.state !== "missing";
    const content = exists ? String(entry?.content ?? "") : "";
    currentMap.set(path, {
      path,
      exists,
      content,
      mode: exists ? String(entry?.mode || "") : "",
      owner: exists ? String(entry?.owner || "") : "",
      sha256: exists ? String(entry?.sha256 || "") : ""
    });
  }
  const snapshotMap = new Map();
  for (const entry of snapshotSource) {
    const path = normalizeComposeConfigFiles([entry?.path])[0];
    const exists = entry?.exists !== false && entry?.state !== "missing";
    const content = exists ? String(entry?.content ?? "") : "";
    snapshotMap.set(path, {
      path,
      exists,
      content,
      mode: exists ? String(entry?.mode || "") : "",
      owner: exists ? String(entry?.owner || "") : "",
      sha256: exists ? String(entry?.sha256 || "") : ""
    });
  }
  const orderedPaths = [];
  const seen = new Set();
  for (const entry of currentSource) {
    const path = normalizeComposeConfigFiles([entry?.path])[0];
    if (!seen.has(path)) {
      seen.add(path);
      orderedPaths.push(path);
    }
  }
  for (const entry of snapshotSource) {
    const path = normalizeComposeConfigFiles([entry?.path])[0];
    if (!seen.has(path)) {
      seen.add(path);
      orderedPaths.push(path);
    }
  }
  const projectValue = options.project ?? currentInput?.project ?? snapshotInput?.project;
  const snapshotIdValue = options.snapshotId ?? snapshotInput?.snapshotId ?? snapshotInput?.snapshot?.snapshotId;
  const project = projectValue ? normalizeComposeProject(projectValue) : "";
  const snapshotId = snapshotIdValue ? normalizeComposeSnapshotId(snapshotIdValue) : "";
  const files = [];
  let totalBytes = 0;
  let totalLines = 0;
  let totalTruncated = false;
  const summary = { added: 0, changed: 0, removed: 0, totalFiles: orderedPaths.length };
  for (const path of orderedPaths) {
    const current = currentMap.get(path) || {
      path,
      exists: false,
      content: "",
      mode: "",
      owner: "",
      sha256: ""
    };
    const snapshot = snapshotMap.get(path) || {
      path,
      exists: false,
      content: "",
      mode: "",
      owner: "",
      sha256: ""
    };
    let status = "";
    if (!current.exists && snapshot.exists) status = "added";
    else if (current.exists && !snapshot.exists) status = "removed";
    else if (current.exists && snapshot.exists) {
      const contentChanged = current.content !== snapshot.content ||
        (current.sha256 && snapshot.sha256 && current.sha256 !== snapshot.sha256);
      const modeChanged = current.mode !== snapshot.mode;
      const ownerChanged = current.owner !== snapshot.owner;
      if (contentChanged || modeChanged || ownerChanged) status = "changed";
    }
    if (!status) continue;
    const changedFile = {
      path,
      status,
      currentExists: current.exists,
      snapshotExists: snapshot.exists,
      snapshotTracked: snapshotMap.has(path),
      currentSha256: current.sha256,
      snapshotSha256: snapshot.sha256,
      currentMode: current.mode,
      snapshotMode: snapshot.mode,
      currentOwner: current.owner,
      snapshotOwner: snapshot.owner,
      contentChanged: current.exists && snapshot.exists
        ? current.content !== snapshot.content ||
          Boolean(current.sha256 && snapshot.sha256 && current.sha256 !== snapshot.sha256)
        : true,
      modeChanged: current.mode !== snapshot.mode,
      ownerChanged: current.owner !== snapshot.owner
    };
    const built = buildComposeFileUnifiedDiff(
      changedFile,
      current.exists ? current.content : "",
      snapshot.exists ? snapshot.content : ""
    );
    const remainingLines = Math.max(0, COMPOSE_DIFF_MAX_TOTAL_LINES - totalLines);
    const remainingBytes = Math.max(0, COMPOSE_DIFF_MAX_TOTAL_BYTES - totalBytes);
    const perFile = remainingLines === 0 || remainingBytes === 0
      ? { text: "", lines: 0, bytes: 0, truncated: true }
      : limitComposeDiffLines(
          built.text.split("\n"),
          Math.min(COMPOSE_DIFF_MAX_FILE_LINES, remainingLines),
          Math.min(COMPOSE_DIFF_MAX_FILE_BYTES, remainingBytes)
        );
    const truncated = perFile.truncated || built.sourceTruncated;
    totalTruncated = totalTruncated || truncated;
    totalLines += perFile.lines;
    totalBytes += perFile.bytes;
    summary[status] += 1;
    files.push({
      ...changedFile,
      diff: perFile.text,
      unifiedDiff: perFile.text,
      diffBytes: perFile.bytes,
      diffLines: perFile.lines,
      addedLines: built.addedLines,
      removedLines: built.removedLines,
      truncated
    });
  }
  const hasChanges = files.length > 0;
  return {
    ok: true,
    project,
    snapshotId,
    direction: "current-to-snapshot",
    restorePreview: true,
    hasChanges,
    noChanges: !hasChanges,
    message: hasChanges ? "" : "当前配置与所选快照一致",
    summary,
    files,
    totalBytes,
    totalLines,
    truncated: totalTruncated
  };
}

function buildComposeConfigDiffCommand(input = {}) {
  const project = normalizeComposeProject(input.project);
  const configFiles = normalizeComposeConfigFiles(input.configFiles);
  const snapshotId = normalizeComposeSnapshotId(input.snapshotId);
  const current = buildComposeConfigReadCommand({ project, configFiles });
  const snapshot = buildComposeSnapshotReadCommand({ project, snapshotId });
  return {
    project,
    configFiles,
    snapshotId,
    currentCommand: current.command,
    snapshotCommand: snapshot.command,
    configCommand: current.command,
    readCommand: snapshot.command
  };
}

function buildComposeSnapshotRestoreCommand(input = {}) {
  const project = normalizeComposeProject(input.project);
  const snapshotId = normalizeComposeSnapshotId(input.snapshotId);
  const configFiles = input.configFiles === undefined || input.configFiles === null
    ? null
    : normalizeComposeConfigFiles(input.configFiles);
  const requestedConfigPathsBase64 = configFiles
    ? Buffer.from([...configFiles].sort().join("\n"), "utf8").toString("base64")
    : "";
  let preRestoreSnapshotId = input.preRestoreSnapshotId
    ? normalizeComposeSnapshotId(input.preRestoreSnapshotId)
    : createComposeSnapshotId();
  if (preRestoreSnapshotId === snapshotId) {
    preRestoreSnapshotId = createComposeSnapshotId();
    if (preRestoreSnapshotId === snapshotId) {
      preRestoreSnapshotId = `cs-${new Date().toISOString().replace(/[-:.TZ]/g, "").slice(0, 14)}-${crypto.randomBytes(4).toString("hex")}`;
      preRestoreSnapshotId = normalizeComposeSnapshotId(preRestoreSnapshotId);
    }
  }
  const baseDirectory = "/var/lib/orbitdesk";
  const projectDirectory = `${COMPOSE_SNAPSHOT_ROOT}/${project}`;
  const snapshotDirectory = `${projectDirectory}/${snapshotId}`;
  const preRestoreDirectory = `${projectDirectory}/${preRestoreSnapshotId}`;
  const workDirectory = `${projectDirectory}/.tmp-${preRestoreSnapshotId}`;
  const lines = [
    "set -e",
    "umask 077",
    ...composeShellHelpers(),
    "command -v base64 >/dev/null 2>&1 || compose_fail 'Base64 tool is unavailable'",
    "command -v mktemp >/dev/null 2>&1 || compose_fail 'mktemp is unavailable'",
    `base=${shellSingleQuote(baseDirectory)}`,
    `root=${shellSingleQuote(COMPOSE_SNAPSHOT_ROOT)}`,
    `project_dir=${shellSingleQuote(projectDirectory)}`,
    `project=${shellSingleQuote(project)}`,
    `snapshot_id=${shellSingleQuote(snapshotId)}`,
    `snapshot_dir=${shellSingleQuote(snapshotDirectory)}`,
    `pre_restore_id=${shellSingleQuote(preRestoreSnapshotId)}`,
    `pre_dir=${shellSingleQuote(preRestoreDirectory)}`,
    `work=${shellSingleQuote(workDirectory)}`,
    `requested_config_paths=${shellSingleQuote(requestedConfigPathsBase64)}`,
    "manifest_value() { awk -v key=\"$1\" 'index($0, key \"=\") == 1 { print substr($0, length(key) + 2); exit }' \"$manifest\"; }",
    "meta_line() { awk -v line=\"$1\" 'NR == line { print; exit }' \"$2\"; }",
    "validate_compose_target() {",
    "  target=$1",
    "  if [ -z \"$target\" ] || [ \"${#target}\" -lt 2 ] || [ \"${#target}\" -gt 512 ]; then return 1; fi",
    "  case \"$target\" in /*) ;; *) return 1 ;; esac",
    "  case \"$target/\" in */../*|*/./*) return 1 ;; esac",
    "  case \"$target\" in *//*) return 1 ;; esac",
    "  orbit_safe_compose_path \"$target\" || return 1",
    "  lower=$(printf '%s' \"$target\" | tr '[:upper:]' '[:lower:]')",
    "  case \"$lower\" in",
    "    /etc/*|/proc/*|/sys/*|/dev/*|/boot/*|/usr/*|/bin/*|/sbin/*|/lib/*|/lib64/*|/run/*|/var/run/*|/snap/*|/var/lib/orbitdesk/*) return 1 ;;",
    "  esac",
    "  case \"$lower\" in *.yml|*.yaml) ;; *) return 1 ;; esac",
    "  return 0",
    "}",
    "if [ -L \"$base\" ] || [ -L \"$root\" ] || [ -L \"$project_dir\" ] || [ -L \"$snapshot_dir\" ] || [ -L \"$pre_dir\" ] || [ -L \"$work\" ]; then compose_fail '快照目录包含符号链接'; fi",
    "if [ ! -d \"$root\" ] || [ ! -d \"$project_dir\" ] || [ ! -d \"$snapshot_dir\" ]; then compose_fail 'Compose 快照不存在'; fi",
    "if [ -e \"$pre_dir\" ] || [ -e \"$work\" ]; then compose_fail 'pre-restore 快照目录已存在'; fi",
    "manifest=\"$snapshot_dir/manifest\"",
    "if [ -L \"$manifest\" ] || [ ! -f \"$manifest\" ]; then compose_fail 'Compose 快照清单不存在或不安全'; fi",
    "manifest_version=$(manifest_value version)",
    "manifest_id=$(manifest_value id)",
    "manifest_project=$(manifest_value project)",
    "manifest_kind=$(manifest_value kind)",
    "manifest_created=$(manifest_value createdAt)",
    "file_count=$(manifest_value fileCount)",
    "manifest_total=$(manifest_value totalBytes)",
    "snapshot_config_paths=$(manifest_value configPaths)",
    "if [ \"$manifest_version\" != '1' ] || [ \"$manifest_id\" != \"$snapshot_id\" ] || [ \"$manifest_project\" != \"$project\" ]; then compose_fail 'Compose 快照清单校验失败'; fi",
    "if [ -z \"$snapshot_config_paths\" ]; then compose_fail 'Compose 快照缺少配置路径清单'; fi",
    "if [ -n \"$requested_config_paths\" ] && [ \"$snapshot_config_paths\" != \"$requested_config_paths\" ]; then compose_fail 'Compose 快照配置路径与当前项目不一致'; fi",
    "case \"$manifest_kind\" in manual|pre-restore) ;; *) compose_fail 'Compose 快照类型无效' ;; esac",
    "case \"$manifest_created\" in ''|*[!0-9]*) compose_fail 'Compose 快照时间无效' ;; esac",
    "case \"$file_count\" in ''|*[!0-9]*) compose_fail 'Compose 快照文件数量无效' ;; esac",
    `if [ "$file_count" -lt 1 ] || [ "$file_count" -gt ${COMPOSE_CONFIG_MAX_FILES} ]; then compose_fail 'Compose 快照文件数量无效'; fi`,
    "case \"$manifest_total\" in ''|*[!0-9]*) compose_fail 'Compose 快照总大小无效' ;; esac",
    `if [ "$manifest_total" -gt ${COMPOSE_CONFIG_MAX_TOTAL_BYTES} ]; then compose_fail 'Compose 快照总大小超过安全上限'; fi`,
    "mkdir \"$work\" || compose_fail '无法创建 pre-restore 快照工作目录'",
    "chmod 700 \"$work\" || compose_fail '无法设置 pre-restore 工作目录权限'",
    "cleanup_restore_snapshot() { rm -rf \"$work\"; }",
    "trap cleanup_restore_snapshot 0 1 2 15",
    "snapshot_total=0",
    "pre_total=0",
    "i=0",
    "while [ \"$i\" -lt \"$file_count\" ]; do",
    "  meta=\"$snapshot_dir/meta-$i\"",
    "  if [ -L \"$meta\" ] || [ ! -f \"$meta\" ]; then compose_fail 'Compose 快照文件元数据缺失或不安全'; fi",
    "  target=$(meta_line 1 \"$meta\")",
    "  state=$(meta_line 2 \"$meta\")",
    "  size=$(meta_line 3 \"$meta\")",
    "  mode=$(meta_line 4 \"$meta\")",
    "  owner=$(meta_line 5 \"$meta\")",
    "  hash=$(meta_line 6 \"$meta\")",
    "  validate_compose_target \"$target\" || compose_fail 'Compose 快照目标路径不安全'",
    "  j=0",
    "  while [ \"$j\" -lt \"$i\" ]; do",
    "    previous=$(meta_line 1 \"$snapshot_dir/meta-$j\")",
    "    if [ \"$previous\" = \"$target\" ]; then compose_fail 'Compose 快照包含重复目标路径'; fi",
    "    j=$((j + 1))",
    "  done",
    "  case \"$size\" in ''|*[!0-9]*) compose_fail 'Compose 快照文件大小无效' ;; esac",
    `  if [ "$size" -gt ${COMPOSE_CONFIG_MAX_FILE_BYTES} ]; then compose_fail 'Compose 快照文件超过安全上限'; fi`,
    "  if [ \"$state\" = 'present' ]; then",
    "    case \"$mode\" in [0-7][0-7][0-7]|[0-7][0-7][0-7][0-7]) ;; *) compose_fail 'Compose 快照文件权限无效' ;; esac",
    "    case \"$owner\" in ''|*[!0-9:]*) compose_fail 'Compose 快照所有者无效' ;; *:*:*|:*|*:) compose_fail 'Compose 快照所有者无效' ;; esac",
    "    if [ \"${#hash}\" -ne 64 ]; then compose_fail 'Compose 快照文件哈希无效'; fi",
    "    case \"$hash\" in *[!0-9a-f]*) compose_fail 'Compose 快照文件哈希无效' ;; esac",
    "    content=\"$snapshot_dir/content-$i\"",
    "    if [ -L \"$content\" ] || [ ! -f \"$content\" ]; then compose_fail 'Compose 快照内容缺失或不安全'; fi",
    "    actual_size=$(orbit_file_size \"$content\") || compose_fail '无法读取 Compose 快照内容大小'",
    "    if [ \"$actual_size\" -ne \"$size\" ]; then compose_fail 'Compose 快照内容大小不匹配'; fi",
    "    actual_hash=$(orbit_hash_file \"$content\") || compose_fail '无法计算 Compose 快照内容哈希'",
    "    if [ \"$actual_hash\" != \"$hash\" ]; then compose_fail 'Compose 快照内容哈希校验失败'; fi",
    "    snapshot_total=$((snapshot_total + size))",
    `    if [ "$snapshot_total" -gt ${COMPOSE_CONFIG_MAX_TOTAL_BYTES} ]; then compose_fail 'Compose 快照总大小超过安全上限'; fi`,
    "  elif [ \"$state\" = 'missing' ]; then",
    "    if [ \"$size\" -ne 0 ] || [ -n \"$mode\" ] || [ -n \"$owner\" ] || [ -n \"$hash\" ]; then compose_fail 'Compose 快照缺失文件元数据无效'; fi",
    "  else",
    "    compose_fail 'Compose 快照文件状态无效'",
    "  fi",
    "  pre_meta=\"$work/meta-$i\"",
    "  if [ -L \"$target\" ]; then compose_fail 'Compose 配置目标不能是符号链接'; fi",
    "  if [ -f \"$target\" ]; then",
    "    precheck_size=$(orbit_file_size \"$target\") || compose_fail '无法读取当前 Compose 配置文件大小'",
    `    if [ "$precheck_size" -gt ${COMPOSE_CONFIG_MAX_FILE_BYTES} ]; then compose_fail '当前 Compose 配置文件超过安全上限'; fi`,
    `    if [ "$((pre_total + precheck_size))" -gt ${COMPOSE_CONFIG_MAX_TOTAL_BYTES} ]; then compose_fail '当前 Compose 配置总大小超过安全上限'; fi`,
    "    cp -a \"$target\" \"$work/content-$i\" || compose_fail '无法创建 pre-restore 配置备份'",
    "    pre_content=\"$work/content-$i\"",
    "    current_size=$(orbit_file_size \"$pre_content\") || compose_fail '无法读取当前 Compose 配置文件大小'",
    `    if [ "$current_size" -gt ${COMPOSE_CONFIG_MAX_FILE_BYTES} ]; then compose_fail '当前 Compose 配置文件超过安全上限'; fi`,
    "    pre_total=$((pre_total + current_size))",
    `    if [ "$pre_total" -gt ${COMPOSE_CONFIG_MAX_TOTAL_BYTES} ]; then compose_fail '当前 Compose 配置总大小超过安全上限'; fi`,
    "    current_mode=$(orbit_file_mode \"$pre_content\") || compose_fail '无法读取当前 Compose 配置文件权限'",
    "    current_owner=$(orbit_file_owner \"$pre_content\") || compose_fail '无法读取当前 Compose 配置文件所有者'",
    "    current_hash=$(orbit_hash_file \"$pre_content\") || compose_fail '无法计算当前 Compose 配置文件哈希'",
    "    chmod 600 \"$work/content-$i\" || compose_fail '无法设置 pre-restore 备份权限'",
    "    printf '%s\\n' \"$target\" 'present' \"$current_size\" \"$current_mode\" \"$current_owner\" \"$current_hash\" > \"$pre_meta\" || compose_fail '无法写入 pre-restore 元数据'",
    "  elif [ -e \"$target\" ]; then",
    "    compose_fail 'Compose 配置目标不是普通文件'",
    "  else",
    "    printf '%s\\n' \"$target\" 'missing' '0' '' '' '' > \"$pre_meta\" || compose_fail '无法写入 pre-restore 缺失状态'",
    "  fi",
    "  chmod 600 \"$pre_meta\" || compose_fail '无法设置 pre-restore 元数据权限'",
    "  i=$((i + 1))",
    "done",
    "if [ \"$snapshot_total\" -ne \"$manifest_total\" ]; then compose_fail 'Compose 快照总大小校验失败'; fi",
    "pre_created_at=$(date +%s) || compose_fail '无法读取 pre-restore 创建时间'",
    "case \"$pre_created_at\" in ''|*[!0-9]*) compose_fail 'pre-restore 创建时间无效' ;; esac",
    "{",
    "  printf 'version=1\\n'",
    "  printf 'id=%s\\n' \"$pre_restore_id\"",
    "  printf 'project=%s\\n' \"$project\"",
    "  printf 'kind=pre-restore\\n'",
    "  printf 'createdAt=%s\\n' \"$pre_created_at\"",
    "  printf 'fileCount=%s\\n' \"$file_count\"",
    "  printf 'configPaths=%s\\n' \"$snapshot_config_paths\"",
    "  printf 'totalBytes=%s\\n' \"$pre_total\"",
    "} > \"$work/manifest\" || compose_fail '无法写入 pre-restore 快照清单'",
    "chmod 600 \"$work/manifest\" || compose_fail '无法设置 pre-restore 快照清单权限'",
    "chmod 700 \"$work\" || compose_fail '无法设置 pre-restore 快照目录权限'",
    "mv \"$work\" \"$pre_dir\" || compose_fail '无法原子提交 pre-restore 快照'",
    "trap - 0 1 2 15",
    "install_snapshot_content() {",
    "  content_file=$1",
    "  target_file=$2",
    "  target_mode=$3",
    "  target_owner=$4",
    "  target_dir=${target_file%/*}",
    "  [ -n \"$target_dir\" ] || target_dir='/'",
    "  orbit_safe_compose_path \"$target_file\" || return 1",
    "  if [ ! -d \"$target_dir\" ]; then return 1; fi",
    "  temp_file=$(mktemp \"$target_dir/.orbitdesk-compose.XXXXXX\") || return 1",
    "  if ! cp -p \"$content_file\" \"$temp_file\"; then rm -f \"$temp_file\"; return 1; fi",
    "  if [ -f \"$target_file\" ]; then",
    "    if command -v getfacl >/dev/null 2>&1 && command -v setfacl >/dev/null 2>&1; then",
    "      getfacl -p \"$target_file\" 2>/dev/null | setfacl --set-file=- \"$temp_file\" >/dev/null 2>&1 || true",
    "    fi",
    "  fi",
    "  if ! chown \"$target_owner\" \"$temp_file\" 2>/dev/null; then rm -f \"$temp_file\"; return 1; fi",
    "  if ! chmod \"$target_mode\" \"$temp_file\"; then rm -f \"$temp_file\"; return 1; fi",
    "  orbit_safe_compose_path \"$target_file\" || { rm -f \"$temp_file\"; return 1; }",
    "  if [ -L \"$target_file\" ] || { [ -e \"$target_file\" ] && [ ! -f \"$target_file\" ]; }; then rm -f \"$temp_file\"; return 1; fi",
    "  if ! mv -f \"$temp_file\" \"$target_file\"; then rm -f \"$temp_file\"; return 1; fi",
    "  return 0",
    "}",
    "apply_snapshot() {",
    "  apply_index=0",
    "  while [ \"$apply_index\" -lt \"$file_count\" ]; do",
    "    apply_meta=\"$snapshot_dir/meta-$apply_index\"",
    "    apply_target=$(meta_line 1 \"$apply_meta\")",
    "    apply_state=$(meta_line 2 \"$apply_meta\")",
    "    apply_mode=$(meta_line 4 \"$apply_meta\")",
    "    apply_owner=$(meta_line 5 \"$apply_meta\")",
    "    orbit_safe_compose_path \"$apply_target\" || return 1",
    "    if [ \"$apply_state\" = 'missing' ]; then",
    "      if [ -L \"$apply_target\" ] || [ -d \"$apply_target\" ]; then return 1; fi",
    "      if [ -e \"$apply_target\" ]; then rm -f \"$apply_target\" || return 1; fi",
    "    else",
    "      install_snapshot_content \"$snapshot_dir/content-$apply_index\" \"$apply_target\" \"$apply_mode\" \"$apply_owner\" || return 1",
    "    fi",
    "    apply_index=$((apply_index + 1))",
    "  done",
    "  return 0",
    "}",
    "rollback_from_pre_restore() {",
    "  rollback_ok=1",
    "  rollback_index=0",
    "  while [ \"$rollback_index\" -lt \"$file_count\" ]; do",
    "    rollback_meta=\"$pre_dir/meta-$rollback_index\"",
    "    rollback_target=$(meta_line 1 \"$rollback_meta\")",
    "    rollback_state=$(meta_line 2 \"$rollback_meta\")",
    "    rollback_mode=$(meta_line 4 \"$rollback_meta\")",
    "    rollback_owner=$(meta_line 5 \"$rollback_meta\")",
    "    if ! orbit_safe_compose_path \"$rollback_target\"; then rollback_ok=0; rollback_index=$((rollback_index + 1)); continue; fi",
    "    if [ \"$rollback_state\" = 'present' ]; then",
    "      if ! install_snapshot_content \"$pre_dir/content-$rollback_index\" \"$rollback_target\" \"$rollback_mode\" \"$rollback_owner\"; then rollback_ok=0; fi",
    "    else",
    "      if [ -d \"$rollback_target\" ] && [ ! -L \"$rollback_target\" ]; then rollback_ok=0; elif ! rm -f \"$rollback_target\"; then rollback_ok=0; fi",
    "    fi",
    "    rollback_index=$((rollback_index + 1))",
    "  done",
    "  [ \"$rollback_ok\" -eq 1 ]",
    "}",
    "emit_restore_result() {",
    "  result_ok=$1",
    "  result_rolled=$2",
    "  printf '__OD_COMPOSE_SNAPSHOT_RESTORE__\\n'",
    "  printf '__OD_RESTORE_OK__=%s\\n' \"$result_ok\"",
    "  printf '__OD_RESTORE_ROLLED_BACK__=%s\\n' \"$result_rolled\"",
    "  printf '__OD_RESTORE_PROJECT__=%s\\n' \"$project\"",
    "  printf '__OD_RESTORE_SNAPSHOT_ID__=%s\\n' \"$snapshot_id\"",
    "  printf '__OD_RESTORE_PRE_ID__=%s\\n' \"$pre_restore_id\"",
    "  printf '__OD_RESTORE_PRE_CREATED_AT__=%s\\n' \"$pre_created_at\"",
    "  printf '__OD_RESTORE_FILE_COUNT__=%s\\n' \"$file_count\"",
    "  printf '__OD_RESTORE_END__\\n'",
    "}",
    "restore_state=prepared",
    "on_restore_exit() {",
    "  exit_code=$?",
    "  trap - 0 1 2 15",
    "  if [ \"$restore_state\" = 'prepared' ]; then",
    "    restore_state=rolling-back",
    "    if rollback_from_pre_restore; then",
    "      printf '%s\\n' 'OrbitDesk: Compose 配置恢复失败，已自动回滚到 pre-restore 状态' >&2",
    "      emit_restore_result 0 1",
    "    else",
    "      printf '%s\\n' \"OrbitDesk: Compose 配置恢复失败，自动回滚未完整完成，请人工检查 pre-restore 快照 $pre_restore_id\" >&2",
    "      emit_restore_result 0 0",
    "    fi",
    "    exit 1",
    "  fi",
    "  exit \"$exit_code\"",
    "}",
    "trap 'on_restore_exit' 0",
    "trap 'exit 129' 1",
    "trap 'exit 130' 2",
    "trap 'exit 143' 15",
    "if apply_snapshot; then",
    "  restore_state=committed",
    "  emit_restore_result 1 0",
    "  exit 0",
    "else",
    "  exit 1",
    "fi"
  ];
  return {
    project,
    configFiles,
    snapshotId,
    preRestoreSnapshotId,
    snapshotDirectory,
    preRestoreSnapshotDirectory: preRestoreDirectory,
    command: lines.join("\n")
  };
}

function parseComposeSnapshotRestore(stdout, options = {}) {
  const rawLines = String(stdout ?? "").replace(/\r/g, "").split("\n");
  const startIndex = rawLines.indexOf("__OD_COMPOSE_SNAPSHOT_RESTORE__");
  if (startIndex < 0) {
    throw new Error("Compose 快照恢复结果格式无效");
  }
  const fields = {};
  let ended = false;
  for (const line of rawLines.slice(startIndex + 1)) {
    if (line === "__OD_RESTORE_END__") {
      ended = true;
      break;
    }
    for (const key of [
      "RESTORE_OK",
      "RESTORE_ROLLED_BACK",
      "RESTORE_PROJECT",
      "RESTORE_SNAPSHOT_ID",
      "RESTORE_PRE_ID",
      "RESTORE_PRE_CREATED_AT",
      "RESTORE_FILE_COUNT"
    ]) {
      const value = composeMarkerValue(line, key);
      if (value !== null) fields[key] = value;
    }
  }
  if (!ended) throw new Error("Compose 快照恢复结果不完整");
  if (!["0", "1"].includes(fields.RESTORE_OK) ||
      !["0", "1"].includes(fields.RESTORE_ROLLED_BACK)) {
    throw new Error("Compose 快照恢复状态无效");
  }
  const restoreOk = fields.RESTORE_OK === "1";
  const rolledBack = fields.RESTORE_ROLLED_BACK === "1";
  if (restoreOk && rolledBack) {
    throw new Error("Compose 快照恢复状态冲突");
  }
  const project = normalizeComposeProject(fields.RESTORE_PROJECT);
  const snapshotId = normalizeComposeSnapshotId(fields.RESTORE_SNAPSHOT_ID);
  const preRestoreSnapshotId = normalizeComposeSnapshotId(fields.RESTORE_PRE_ID);
  if (options.project && project !== normalizeComposeProject(options.project)) {
    throw new Error("Compose 快照恢复项目不匹配");
  }
  if (options.snapshotId && snapshotId !== normalizeComposeSnapshotId(options.snapshotId)) {
    throw new Error("Compose 快照恢复标识不匹配");
  }
  if (options.preRestoreSnapshotId &&
      preRestoreSnapshotId !== normalizeComposeSnapshotId(options.preRestoreSnapshotId)) {
    throw new Error("pre-restore 快照标识不匹配");
  }
  const preCreatedSeconds = normalizeComposeNonNegativeInteger(
    fields.RESTORE_PRE_CREATED_AT,
    253402300799,
    "pre-restore 创建时间"
  );
  const fileCount = normalizeComposeNonNegativeInteger(
    fields.RESTORE_FILE_COUNT,
    COMPOSE_CONFIG_MAX_FILES,
    "Compose 快照恢复文件数量"
  );
  if (fileCount < 1) throw new Error("Compose 快照恢复文件数量无效");
  return {
    ok: restoreOk,
    restored: restoreOk,
    rolledBack,
    project,
    snapshotId,
    preRestoreSnapshotId,
    preRestoreCreatedAt: preCreatedSeconds * 1000,
    preRestoreCreatedAtSeconds: preCreatedSeconds,
    fileCount
  };
}
function buildContainerInspectCommand(containerIdInput) {
  const containerId = normalizeContainerId(containerIdInput);
  const format = [
    "{{.Name}}",
    "{{.State.Status}}",
    "{{.State.Running}}",
    "{{.State.StartedAt}}",
    "{{.State.FinishedAt}}",
    "{{.RestartCount}}",
    "{{.Config.Image}}",
    "{{.Config.WorkingDir}}",
    "{{.HostConfig.RestartPolicy.Name}}",
    "{{.NetworkSettings.IPAddress}}"
  ].join("|");
  return {
    containerId,
    command: `docker inspect --format ${shellSingleQuote(format)} ${shellSingleQuote(containerId)} 2>&1 | head -c 32768`
  };
}

function parseContainerInspect(stdout, containerIdInput) {
  const containerId = normalizeContainerId(containerIdInput);
  const line = stripControl(stdout).split("\n").map((item) => item.trim()).find(Boolean) || "";
  if (!line) {
    return { ok: false, containerId, error: "未读取到容器详情" };
  }
  const fields = line.split("|");
  if (fields.length < 10) {
    return { ok: false, containerId, error: "容器详情格式无效" };
  }
  return {
    ok: true,
    containerId,
    name: fields[0].replace(/^\//, ""),
    status: fields[1],
    running: fields[2].toLowerCase() === "true",
    startedAt: fields[3],
    finishedAt: fields[4],
    restartCount: Math.max(0, Number(fields[5]) || 0),
    image: fields[6],
    workingDir: fields[7],
    restartPolicy: fields[8],
    ipAddress: fields[9]
  };
}

function normalizeIpv4(value) {
  const address = String(value || "").trim();
  if (net.isIP(address) !== 4) throw new Error("IPv4 地址无效");
  return address;
}

function normalizePrefix(value) {
  const prefix = Number(value);
  if (!Number.isInteger(prefix) || prefix < 1 || prefix > 32) {
    throw new Error("子网前缀必须是 1–32 的整数");
  }
  return prefix;
}

function normalizeDnsList(value) {
  const items = Array.isArray(value)
    ? value
    : String(value || "").split(/[\s,]+/);
  const dns = [];
  for (const raw of items) {
    const address = String(raw || "").trim();
    if (!address) continue;
    if (![4, 6].includes(net.isIP(address))) throw new Error("DNS 地址无效");
    if (!dns.includes(address)) dns.push(address);
  }
  if (dns.length > 4) throw new Error("最多配置 4 个 DNS 服务器");
  return dns;
}

function normalizeNetworkInterface(value) {
  const name = String(value || "").trim();
  if (!/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,31}$/.test(name) ||
      ["lo", "all", "default"].includes(name.toLowerCase())) {
    throw new Error("网络接口名称无效");
  }
  return name;
}

function normalizeRouteDestination(value) {
  const raw = String(value || "").trim();
  if (raw === "default") return "default";
  const match = raw.match(/^([^/\s]+)\/(\d+)$/);
  if (!match) throw new Error("静态路由目标必须是 default 或 CIDR");
  const address = match[1];
  const prefix = Number(match[2]);
  const family = net.isIP(address);
  if (!family) throw new Error("静态路由目标地址无效");
  const maxPrefix = family === 4 ? 32 : 128;
  if (!Number.isInteger(prefix) || prefix < 0 || prefix > maxPrefix) {
    throw new Error("静态路由前缀长度无效");
  }
  return `${address}/${prefix}`;
}

function normalizeRouteGateway(value) {
  const raw = String(value || "").trim();
  if (!raw) return "";
  if (![4, 6].includes(net.isIP(raw))) {
    throw new Error("静态路由网关地址无效");
  }
  return raw;
}

function normalizeRouteAction(value) {
  const action = String(value || "").trim().toLowerCase();
  if (!["add", "delete"].includes(action)) {
    throw new Error("静态路由操作无效");
  }
  return action;
}

function normalizeRouteMetric(value) {
  if (value === undefined || value === null || value === "") return null;
  const metric = Number(value);
  if (!Number.isInteger(metric) || metric < 1 || metric > 65535) {
    throw new Error("路由度量必须是 1–65535 的整数");
  }
  return metric;
}

function normalizeRouteInput(input = {}) {
  const action = normalizeRouteAction(input.action);
  const destination = normalizeRouteDestination(input.destination);
  const gateway = normalizeRouteGateway(input.gateway);
  const deviceRaw = String(input.device || "").trim();
  const device = deviceRaw ? normalizeNetworkInterface(deviceRaw) : "";
  const metric = normalizeRouteMetric(input.metric);
  const persist = input.persist !== false && input.persist !== "false";
  if (action === "add" && !gateway && !device) {
    throw new Error("新增静态路由至少需要网关或网络接口");
  }
  if (gateway && destination !== "default" &&
      destination.includes(":") !== gateway.includes(":")) {
    throw new Error("静态路由目标与网关地址族不一致");
  }
  if (persist && !device) {
    throw new Error("持久化静态路由必须指定网络接口");
  }
  return { action, destination, gateway, device, metric, persist };
}

function normalizeVlanInput(input = {}) {
  const action = String(input.action || "").trim().toLowerCase();
  if (!["create", "delete"].includes(action)) {
    throw new Error("VLAN 操作无效");
  }
  const parent = normalizeNetworkInterface(input.parent);
  const vlanId = Number(input.vlanId);
  if (!Number.isInteger(vlanId) || vlanId < 1 || vlanId > 4094) {
    throw new Error("VLAN ID 必须是 1–4094 的整数");
  }
  return {
    action,
    parent,
    vlanId,
    name: `odv${vlanId}`,
    connectionName: `orbitdesk-vlan-${parent}-${vlanId}`
  };
}

const NETWORK_BACKEND_DETECTION = [
  "if command -v nmcli >/dev/null 2>&1 && nmcli -t -f RUNNING general status 2>/dev/null | grep -q running; then backend=networkmanager",
  "elif command -v netplan >/dev/null 2>&1 && [ -d /etc/netplan ]; then backend=netplan",
  "elif command -v networkctl >/dev/null 2>&1 && [ -d /etc/systemd/network ]; then backend=systemd-networkd",
  "else backend=unsupported",
  "fi"
].join("\n");

function routeEntryHash(route) {
  return crypto
    .createHash("sha1")
    .update([
      route.destination,
      route.gateway,
      route.device,
      route.metric ?? ""
    ].join("|"))
    .digest("hex")
    .slice(0, 12);
}

function buildRouteCommand(input = {}) {
  const route = normalizeRouteInput(input);
  const family = route.destination.includes(":") || route.gateway.includes(":")
    ? 6
    : 4;
  const ipFamily = family === 6 ? " -6" : "";
  const routeArgs = [
    route.action === "add" ? "replace" : "del",
    shellSingleQuote(route.destination)
  ];
  if (route.gateway) routeArgs.push("via", shellSingleQuote(route.gateway));
  if (route.device) routeArgs.push("dev", shellSingleQuote(route.device));
  if (route.metric !== null) routeArgs.push("metric", String(route.metric));
  if (!route.persist) {
    const command = [
      "if ! command -v ip >/dev/null 2>&1; then printf '%s\\n' 'OrbitDesk: ip is unavailable' >&2; exit 127; fi",
      "printf '__OD_BACKEND__=temporary\\n'",
      `ip${ipFamily} route ${routeArgs.join(" ")}`
    ].join("\n");
    return { ...route, backend: "temporary", command };
  }
  const hash = routeEntryHash(route);
  const configDestination = route.destination === "default"
    ? (family === 6 ? "::/0" : "0.0.0.0/0")
    : route.destination;
  const nmBackup = `/var/lib/orbitdesk/backups/network-networkmanager-route-${backupStamp()}.bak`;
  const networkdBackup = `/var/lib/orbitdesk/backups/network-systemd-networkd-route-${backupStamp()}.bak`;
  const netplanBackup = `/var/lib/orbitdesk/backups/network-netplan-route-${backupStamp()}.bak`;
  const nmSpec = shellSingleQuote(
    [configDestination, route.gateway, route.metric ?? ""]
      .filter((item) => item !== "")
      .join(" ")
  );
  const routeFamily = family === 6 ? "ipv6.routes" : "ipv4.routes";
  const nmAction = route.action === "add" ? `+${routeFamily}` : `-${routeFamily}`;
  const systemdLines = [
    "[Route]",
    `Destination=${configDestination}`,
    ...(route.gateway ? [`Gateway=${route.gateway}`] : ["Scope=link"]),
    ...(route.metric !== null ? [`Metric=${route.metric}`] : [])
  ].join("\n");
  const netplanRouteFile = `/etc/netplan/90-orbitdesk-route-${route.device}-${hash}.yaml`;
  const netplanLines = [
    "network:",
    "  version: 2",
    "  ethernets:",
    `    ${route.device}:`,
    "      routes:",
    `        - to: ${route.destination}`,
    ...(route.gateway ? [`          via: ${route.gateway}`] : ["          scope: link"]),
    ...(route.metric !== null ? [`          metric: ${route.metric}`] : [])
  ].join("\n");
  const command = [
    "set -e",
    "backup=''",
    "restore() { :; }",
    NETWORK_BACKEND_DETECTION,
    "case \"$backend\" in",
    "  networkmanager)",
    `    iface=${shellSingleQuote(route.device)}`,
    `    backup=${shellSingleQuote(nmBackup)}`,
    "    conn=$(nmcli -t -f NAME,DEVICE con show --active 2>/dev/null | awk -F: -v dev=\"$iface\" '$2==dev{print $1; exit}')",
    "    if [ -z \"$conn\" ]; then printf '%s\\n' 'OrbitDesk: no active NetworkManager connection for interface' >&2; exit 1; fi",
    "    file=$(nmcli -t -f NAME,FILENAME con show 2>/dev/null | awk -F: -v name=\"$conn\" '$1==name{print $2; exit}')",
    "    if [ -z \"$file\" ] || [ ! -f \"$file\" ]; then printf '%s\\n' 'OrbitDesk: NetworkManager connection file unavailable' >&2; exit 1; fi",
    "    mkdir -p /var/lib/orbitdesk/backups",
    "    cp -a \"$file\" \"$backup\"",
    "    printf '%s\\n%s\\n' \"$file\" \"nm:$conn\" > \"$backup.meta\"",
    "    restore() { cp -a \"$backup\" \"$file\"; nmcli connection reload >/dev/null 2>&1 || true; nmcli connection up \"$conn\" >/dev/null 2>&1 || true; }",
    `    if ! nmcli connection modify "$conn" ${shellSingleQuote(nmAction)} ${nmSpec}; then restore; exit 1; fi`,
    "    if ! nmcli connection up \"$conn\"; then restore; exit 1; fi",
    "    printf '__OD_BACKEND__=networkmanager\\n__OD_BACKUP__=%s\\n' \"$backup\"",
    "    ;;",
    "  systemd-networkd)",
    `    iface=${shellSingleQuote(route.device)}`,
    `    backup=${shellSingleQuote(networkdBackup)}`,
    "    network_file=$(networkctl status \"$iface\" 2>/dev/null | awk -F: '/Network File:/{sub(/^[ \\t]+/,\"\",$2); print $2; exit}')",
    "    if [ -z \"$network_file\" ] || [ ! -f \"$network_file\" ]; then printf '%s\\n' 'OrbitDesk: active systemd-networkd file not found' >&2; exit 1; fi",
    "    dir=\"${network_file}.d\"",
    `    route_file="$dir/90-orbitdesk-route-${hash}.conf"`,
    "    mkdir -p /var/lib/orbitdesk/backups",
    "    if [ -f \"$route_file\" ]; then cp -a \"$route_file\" \"$backup\"; else : > \"$backup\"; fi",
    "    printf '%s\\n%s\\n' \"$route_file\" \"networkd:$iface\" > \"$backup.meta\"",
    "    restore() { if [ -s \"$backup\" ]; then cp -a \"$backup\" \"$route_file\"; else rm -f \"$route_file\"; fi; networkctl reload >/dev/null 2>&1 || true; networkctl reconfigure \"$iface\" >/dev/null 2>&1 || true; }",
    route.action === "add"
      ? `    mkdir -p "$dir"\n    cat > "$route_file" <<'OD_EOF'\n${systemdLines}\nOD_EOF`
      : "    if [ ! -f \"$route_file\" ]; then printf '%s\\n' 'OrbitDesk: managed route file not found' >&2; exit 1; fi\n    rm -f \"$route_file\"",
    "    if ! ( networkctl reload && networkctl reconfigure \"$iface\" ); then restore; exit 1; fi",
    "    printf '__OD_BACKEND__=systemd-networkd\\n__OD_BACKUP__=%s\\n' \"$backup\"",
    "    ;;",
    "  netplan)",
    `    backup=${shellSingleQuote(netplanBackup)}`,
    `    route_file=${shellSingleQuote(netplanRouteFile)}`,
    "    mkdir -p /var/lib/orbitdesk/backups",
    "    if [ -f \"$route_file\" ]; then cp -a \"$route_file\" \"$backup\"; else : > \"$backup\"; fi",
    "    printf '%s\\n%s\\n' \"$route_file\" 'netplan' > \"$backup.meta\"",
    "    restore() { if [ -s \"$backup\" ]; then cp -a \"$backup\" \"$route_file\"; else rm -f \"$route_file\"; fi; netplan generate >/dev/null 2>&1 || true; netplan apply >/dev/null 2>&1 || true; }",
    route.action === "add"
      ? `    cat > "$route_file" <<'OD_EOF'\n${netplanLines}\nOD_EOF\n    chmod 600 "$route_file"`
      : "    if [ ! -f \"$route_file\" ]; then printf '%s\\n' 'OrbitDesk: managed route file not found' >&2; exit 1; fi\n    rm -f \"$route_file\"",
    "    if ! ( netplan generate && netplan apply ); then restore; exit 1; fi",
    "    printf '__OD_BACKEND__=netplan\\n__OD_BACKUP__=%s\\n' \"$backup\"",
    "    ;;",
    "  *) printf '%s\\n' 'OrbitDesk: unsupported network backend' >&2; exit 2 ;;",
    "esac"
  ].join("\n");
  return { ...route, backend: "auto", command };
}

function buildVlanCommand(input = {}) {
  const vlan = normalizeVlanInput(input);
  const name = shellSingleQuote(vlan.name);
  const parent = shellSingleQuote(vlan.parent);
  const connection = shellSingleQuote(vlan.connectionName);
  const vlanId = String(vlan.vlanId);
  const netdevFile = `/etc/systemd/network/90-orbitdesk-${vlan.name}.netdev`;
  const networkFile = `/etc/systemd/network/90-orbitdesk-${vlan.name}.network`;
  const netplanFile = `/etc/netplan/90-orbitdesk-vlan-${vlan.name}.yaml`;
  const netdevContent = [
    "[NetDev]",
    `Name=${vlan.name}`,
    "Kind=vlan",
    "",
    "[VLAN]",
    `Id=${vlan.vlanId}`
  ].join("\n");
  const networkContent = [
    "[Match]",
    `Name=${vlan.name}`,
    "",
    "[Network]",
    `VLAN=${vlan.parent}`
  ].join("\n");
  const netplanContent = [
    "network:",
    "  version: 2",
    "  ethernets:",
    `    ${vlan.parent}:`,
    "      vlans:",
    `        ${vlan.name}:`,
    `          id: ${vlan.vlanId}`
  ].join("\n");
  const command = [
    NETWORK_BACKEND_DETECTION,
    "case \"$backend\" in",
    "  networkmanager)",
    `    con_name=${connection}`,
    `    ifname=${name}`,
    vlan.action === "create"
      ? [
          "    if nmcli -t -f NAME con show 2>/dev/null | grep -Fxq \"$con_name\"; then printf '%s\\n' 'OrbitDesk: VLAN connection already exists' >&2; exit 1; fi",
          `    if ! nmcli con add type vlan con-name "$con_name" ifname "$ifname" dev ${parent} id ${vlanId} ipv4.method disabled ipv6.method ignore; then exit 1; fi`,
          "    if ! nmcli con up \"$con_name\"; then nmcli con delete \"$con_name\" >/dev/null 2>&1 || true; exit 1; fi"
        ].join("\n")
      : [
          "    if ! nmcli -t -f NAME con show 2>/dev/null | grep -Fxq \"$con_name\"; then printf '%s\\n' 'OrbitDesk: VLAN connection not found' >&2; exit 1; fi",
          "    nmcli con delete \"$con_name\""
        ].join("\n"),
    "    printf '__OD_BACKEND__=networkmanager\\n__OD_NAME__=%s\\n' \"$ifname\"",
    "    ;;",
    "  systemd-networkd)",
    `    netdev=${shellSingleQuote(netdevFile)}`,
    `    network=${shellSingleQuote(networkFile)}`,
    vlan.action === "create"
      ? [
          "    if [ -e \"$netdev\" ] || [ -e \"$network\" ]; then printf '%s\\n' 'OrbitDesk: VLAN config already exists' >&2; exit 1; fi",
          `    cat > "$netdev" <<'OD_EOF'\n${netdevContent}\nOD_EOF`,
          `    cat > "$network" <<'OD_EOF'\n${networkContent}\nOD_EOF`,
          "    if ! networkctl reload; then rm -f \"$netdev\" \"$network\"; networkctl reload >/dev/null 2>&1 || true; exit 1; fi"
        ].join("\n")
      : [
          "    if [ ! -e \"$netdev\" ] && [ ! -e \"$network\" ]; then printf '%s\\n' 'OrbitDesk: VLAN config not found' >&2; exit 1; fi",
          "    rm -f \"$netdev\" \"$network\"",
          "    networkctl reload"
        ].join("\n"),
    `    printf '__OD_BACKEND__=systemd-networkd\\n__OD_NAME__=%s\\n' ${name}`,
    "    ;;",
    "  netplan)",
    `    file=${shellSingleQuote(netplanFile)}`,
    vlan.action === "create"
      ? [
          "    if [ -e \"$file\" ]; then printf '%s\\n' 'OrbitDesk: VLAN config already exists' >&2; exit 1; fi",
          `    cat > "$file" <<'OD_EOF'\n${netplanContent}\nOD_EOF\n    chmod 600 "$file"`,
          "    if ! ( netplan generate && netplan apply ); then rm -f \"$file\"; ( netplan generate && netplan apply ) >/dev/null 2>&1 || true; exit 1; fi"
        ].join("\n")
      : [
          "    if [ ! -e \"$file\" ]; then printf '%s\\n' 'OrbitDesk: VLAN config not found' >&2; exit 1; fi",
          "    rm -f \"$file\"",
          "    netplan generate && netplan apply"
        ].join("\n"),
    `    printf '__OD_BACKEND__=netplan\\n__OD_NAME__=%s\\n' ${name}`,
    "    ;;",
    "  *) printf '%s\\n' 'OrbitDesk: unsupported network backend' >&2; exit 2 ;;",
    "esac"
  ].join("\n");
  return { ...vlan, backend: "auto", command };
}

function normalizeNetworkConfigInput(input = {}) {
  const backend = String(input.backend || "").trim().toLowerCase();
  if (!["netplan", "systemd-networkd", "networkmanager"].includes(backend)) {
    throw new Error("不支持的网络配置后端");
  }
  const interfaceName = normalizeNetworkInterface(
    input.interface || input.interfaceName
  );
  const mode = String(input.mode || "dhcp").trim().toLowerCase();
  if (!["dhcp", "static"].includes(mode)) {
    throw new Error("网络配置模式无效");
  }
  let address = "";
  let prefix = null;
  let gateway = "";
  if (mode === "static") {
    address = normalizeIpv4(input.address);
    prefix = normalizePrefix(input.prefix);
    if (input.gateway !== undefined && input.gateway !== null && String(input.gateway).trim() !== "") {
      gateway = normalizeIpv4(input.gateway);
    }
  }
  const dns = normalizeDnsList(input.dns);
  return { backend, interfaceName, mode, address, prefix, gateway, dns };
}

function buildNetworkConfigStatusCommand() {
  return [
    "printf '__OD_BACKEND__\\n'; if command -v nmcli >/dev/null 2>&1 && nmcli -t -f RUNNING general status 2>/dev/null | grep -q running; then echo networkmanager; elif command -v netplan >/dev/null 2>&1 && [ -d /etc/netplan ]; then echo netplan; elif command -v networkctl >/dev/null 2>&1 && [ -d /etc/systemd/network ]; then echo systemd-networkd; else echo unsupported; fi",
    "printf '__OD_LINKS__\\n'; { if command -v ip >/dev/null 2>&1; then ip -o link show 2>/dev/null; elif command -v ifconfig >/dev/null 2>&1; then ifconfig -a 2>/dev/null; fi; } | head -n 120",
    "printf '__OD_ADDRS__\\n'; { if command -v ip >/dev/null 2>&1; then ip -o addr show 2>/dev/null; fi; } | head -n 160",
    "printf '__OD_CONFIGS__\\n'; { ls -1 /etc/netplan/*.yaml /etc/netplan/*.yml /etc/systemd/network/*.network /etc/NetworkManager/system-connections/* 2>/dev/null; } | head -n 80",
    `printf '__OD_BACKUPS__\\n'; ${backupListShell()}`
  ].join("\n");
}

function parseNetworkConfigStatus(stdout) {
  const sections = splitMarkedSections(stdout, [
    "BACKEND",
    "LINKS",
    "ADDRS",
    "CONFIGS",
    "BACKUPS"
  ]);
  const backend = compactLines(sections.BACKEND.join("\n"), 2).pop() || "unsupported";
  const interfaces = new Map();
  parseLinks(interfaces, compactLines(sections.LINKS.join("\n"), 120));
  parseLinuxAddresses(interfaces, compactLines(sections.ADDRS.join("\n"), 160));
  return {
    ok: true,
    backend: ["netplan", "systemd-networkd", "networkmanager"].includes(backend)
      ? backend
      : "unsupported",
    interfaces: [...interfaces.values()].slice(0, 60),
    configFiles: compactLines(sections.CONFIGS.join("\n"), 80),
    backups: parseBackupItems(compactLines(sections.BACKUPS.join("\n"), 60))
      .filter((item) => item.id.startsWith("network-")),
    writable: ["netplan", "systemd-networkd", "networkmanager"].includes(backend)
  };
}

function netplanConfigText(input) {
  const lines = [
    "network:",
    "  version: 2",
    "  renderer: networkd",
    "  ethernets:",
    `    ${input.interfaceName}:`
  ];
  if (input.mode === "dhcp") {
    lines.push("      dhcp4: true");
  } else {
    lines.push(
      "      dhcp4: false",
      `      addresses: [${input.address}/${input.prefix}]`
    );
    if (input.gateway) {
      lines.push(
        "      routes:",
        "        - to: default",
        `          via: ${input.gateway}`
      );
    }
  }
  if (input.dns.length) {
    lines.push(
      "      nameservers:",
      `        addresses: [${input.dns.join(", ")}]`
    );
  }
  return lines.join("\n");
}

function networkdConfigText(input) {
  const lines = [
    "[Match]",
    `Name=${input.interfaceName}`,
    "",
    "[Network]"
  ];
  if (input.mode === "dhcp") {
    lines.push("DHCP=yes");
  } else {
    lines.push(`Address=${input.address}/${input.prefix}`);
    if (input.gateway) lines.push(`Gateway=${input.gateway}`);
  }
  if (input.dns.length) lines.push(`DNS=${input.dns.join(" ")}`);
  return lines.join("\n");
}

function buildNetworkConfigApplyCommand(input = {}) {
  const config = normalizeNetworkConfigInput(input);
  const backupId = `network-${config.backend}-${config.interfaceName}-${backupStamp()}.bak`;
  const backupPath = `/var/lib/orbitdesk/backups/${backupId}`;
  if (config.backend === "networkmanager") {
    const method = config.mode === "static" ? "manual" : "auto";
    const addresses = config.mode === "static" ? `${config.address}/${config.prefix}` : "";
    const gateway = config.mode === "static" ? config.gateway : "";
    const dns = config.dns.join(" ");
    const lines = [
      "set -e",
      `iface=${shellSingleQuote(config.interfaceName)}`,
      `backup=${shellSingleQuote(backupPath)}`,
      "conn=$(nmcli -t -f NAME,DEVICE con show --active 2>/dev/null | awk -F: -v dev=\"$iface\" '$2==dev{print $1; exit}')",
      "if [ -z \"$conn\" ]; then printf '%s\\n' 'OrbitDesk: no active NetworkManager connection for interface' >&2; exit 1; fi",
      "file=$(nmcli -t -f NAME,FILENAME con show 2>/dev/null | awk -F: -v name=\"$conn\" '$1==name{print $2; exit}')",
      "if [ -z \"$file\" ] || [ ! -f \"$file\" ]; then printf '%s\\n' 'OrbitDesk: NetworkManager connection file unavailable' >&2; exit 1; fi",
      "mkdir -p /var/lib/orbitdesk/backups",
      "cp -a \"$file\" \"$backup\"",
      "printf '%s\\n%s\\n' \"$file\" \"nm:$conn\" > \"$backup.meta\"",
      "restore() { cp -a \"$backup\" \"$file\"; nmcli connection reload >/dev/null 2>&1 || true; nmcli connection up \"$conn\" >/dev/null 2>&1 || true; }",
      `if ! nmcli connection modify "$conn" ipv4.method ${method} ipv4.addresses ${shellSingleQuote(addresses)} ipv4.gateway ${shellSingleQuote(gateway)} ipv4.dns ${shellSingleQuote(dns)}; then restore; exit 1; fi`,
      "if ! nmcli connection up \"$conn\"; then restore; exit 1; fi",
      "printf '__OD_BACKUP__=%s\\n' \"$backup\""
    ];
    return {
      ...config,
      backupId,
      backupPath,
      targetPath: "",
      command: lines.join("\n")
    };
  }
  const isNetplan = config.backend === "netplan";
  const targetPath = isNetplan
    ? `/etc/netplan/90-orbitdesk-${config.interfaceName}.yaml`
    : `/etc/systemd/network/90-orbitdesk-${config.interfaceName}.network`;
  const reloadHint = isNetplan ? "netplan" : `networkd:${config.interfaceName}`;
  const content = isNetplan ? netplanConfigText(config) : networkdConfigText(config);
  const reload = isNetplan
    ? "netplan generate && netplan apply"
    : `networkctl reload && networkctl reconfigure ${shellSingleQuote(config.interfaceName)}`;
  const lines = [
    "set -e",
    `target=${shellSingleQuote(targetPath)}`,
    `backup=${shellSingleQuote(backupPath)}`,
    "meta=\"$backup.meta\"",
    "mkdir -p /var/lib/orbitdesk/backups",
    "if [ -f \"$target\" ]; then cp -a \"$target\" \"$backup\"; else : > \"$backup\"; fi",
    `printf '%s\\n%s\\n' "$target" ${shellSingleQuote(reloadHint)} > "$meta"`,
    "restore() { if [ -s \"$backup\" ]; then cp -a \"$backup\" \"$target\"; else rm -f \"$target\"; fi; ( " + reload + " ) >/dev/null 2>&1 || true; }",
    "cat > \"$target\" <<'OD_EOF'",
    content,
    "OD_EOF",
    isNetplan ? "chmod 600 \"$target\"" : "chmod 644 \"$target\"",
    `if ! ( ${reload} ); then restore; exit 1; fi`,
    "printf '__OD_BACKUP__=%s\\n' \"$backup\""
  ];
  return {
    ...config,
    backupId,
    backupPath,
    targetPath,
    command: lines.join("\n")
  };
}

function buildNetworkConfigRollbackCommand(backupIdInput) {
  return buildRollbackCommand(backupIdInput);
}

function normalizeNetworkName(value) {
  const name = String(value || "").trim().replace(/\s+/g, " ");
  if (!name || name.length > 48 ||
      /[\u0000-\u001f\u007f;|&$`<>]/.test(name)) {
    throw new Error("配置档案名称无效");
  }
  return name;
}

function normalizeNetworkProfileId(value) {
  const id = String(value || "").trim();
  if (!/^np-[A-Za-z0-9_-]{6,72}$/.test(id)) {
    throw new Error("配置档案标识无效");
  }
  return id;
}

function normalizeNetworkProfile(input = {}) {
  const config = normalizeNetworkConfigInput(input);
  return {
    name: normalizeNetworkName(input.name),
    description: String(input.description || "")
      .replace(/[\u0000-\u001f\u007f]/g, " ")
      .replace(/\s+/g, " ")
      .trim()
      .slice(0, 160),
    backend: config.backend,
    interfaceName: config.interfaceName,
    mode: config.mode,
    address: config.address,
    prefix: config.prefix,
    gateway: config.gateway,
    dns: config.dns
  };
}

function networkProfileHash(profile) {
  const normalized = normalizeNetworkProfile(profile);
  return crypto
    .createHash("sha256")
    .update([
      normalized.name,
      normalized.backend,
      normalized.interfaceName,
      normalized.mode,
      normalized.address,
      normalized.prefix ?? "",
      normalized.gateway,
      normalized.dns.join(",")
    ].join("|"))
    .digest("hex");
}

function parseNetworkProfiles(stdout) {
  const rawLines = stripControl(stdout).replace(/\r/g, "").split("\n");
  const beginIndex = rawLines.findIndex((line) =>
    line.startsWith("__OD_NETWORK_PROFILE_BEGIN__=")
  );
  if (beginIndex < 0 || !rawLines.includes("__OD_NETWORK_PROFILE_END__")) {
    throw new Error("网络配置档案结果格式无效");
  }
  const profiles = [];
  let current = null;
  for (const line of rawLines.slice(beginIndex)) {
    if (line === "__OD_NETWORK_PROFILE_END__") break;
    if (line.startsWith("__OD_NETWORK_PROFILE_BEGIN__=")) {
      if (current) throw new Error("网络配置档案边界无效");
      current = {
        id: normalizeNetworkProfileId(
          line.slice("__OD_NETWORK_PROFILE_BEGIN__=".length)
        ),
        fields: {}
      };
      continue;
    }
    if (line === "__OD_NETWORK_PROFILE_ITEM_END__") {
      if (!current) throw new Error("网络配置档案条目无效");
      try {
        const interfaceName = current.fields.interfaceName ||
          current.fields.interface;
        const profile = normalizeNetworkProfile({
          name: current.fields.name,
          description: current.fields.description,
          backend: current.fields.backend,
          interfaceName,
          mode: current.fields.mode,
          address: current.fields.address,
          prefix: current.fields.prefix,
          gateway: current.fields.gateway,
          dns: current.fields.dns,
          confirm: true
        });
        profiles.push({
          ...profile,
          id: current.id,
          createdAt: Number(current.fields.createdAt) || 0,
          updatedAt: Number(current.fields.updatedAt) || 0,
          hash: networkProfileHash(profile)
        });
      } catch {
        // Ignore malformed entries in a server-owned profile directory.
      }
      current = null;
      continue;
    }
    if (!current) continue;
    const match = line.match(/^([A-Za-z][A-Za-z0-9_]*)=(.*)$/);
    if (!match) continue;
    current.fields[match[1]] = match[2];
  }
  if (current) throw new Error("网络配置档案结果不完整");
  return {
    ok: true,
    profiles: profiles.slice(0, 100),
    total: profiles.length
  };
}

function buildNetworkProfileCreateCommand(input = {}) {
  const profile = normalizeNetworkProfile(input);
  const id = input.id ? normalizeNetworkProfileId(input.id) : `np-${Date.now().toString(36)}-${crypto.randomBytes(5).toString("hex")}`;
  const lines = [
    "set -e",
    "umask 077",
    `root=${shellSingleQuote("/var/lib/orbitdesk/network-profiles")}`,
    `profile_dir=${shellSingleQuote(`/var/lib/orbitdesk/network-profiles/${id}`)}`,
    `profile_id=${shellSingleQuote(id)}`,
    "if [ -L \"$root\" ] || [ -L \"$profile_dir\" ]; then printf '%s\\n' 'OrbitDesk: profile directory contains symlink' >&2; exit 1; fi",
    "if [ -e \"$profile_dir\" ]; then printf '%s\\n' 'OrbitDesk: profile id already exists' >&2; exit 1; fi",
    "mkdir -p \"$root\" || exit 1",
    "chmod 700 \"$root\" || exit 1",
    "count=$(find \"$root\" -mindepth 1 -maxdepth 1 -type d -name 'np-*' 2>/dev/null | wc -l | tr -d ' ')",
    "if [ \"$count\" -ge 100 ]; then printf '%s\\n' 'OrbitDesk: network profile limit reached' >&2; exit 1; fi",
    "mkdir \"$profile_dir\" || exit 1",
    "chmod 700 \"$profile_dir\" || exit 1",
    `printf '%s\\n' ${shellSingleQuote(profile.name)} > "$profile_dir/name"`,
    `printf '%s\\n' ${shellSingleQuote(profile.description)} > "$profile_dir/description"`,
    `printf '%s\\n' ${shellSingleQuote(profile.backend)} > "$profile_dir/backend"`,
    `printf '%s\\n' ${shellSingleQuote(profile.interfaceName)} > "$profile_dir/interfaceName"`,
    `printf '%s\\n' ${shellSingleQuote(profile.mode)} > "$profile_dir/mode"`,
    `printf '%s\\n' ${shellSingleQuote(profile.address)} > "$profile_dir/address"`,
    `printf '%s\\n' ${shellSingleQuote(profile.prefix ?? "")} > "$profile_dir/prefix"`,
    `printf '%s\\n' ${shellSingleQuote(profile.gateway)} > "$profile_dir/gateway"`,
    `printf '%s\\n' ${shellSingleQuote(profile.dns.join(" "))} > "$profile_dir/dns"`,
    "now=$(date +%s) || exit 1",
    "printf '%s\\n' \"$now\" > \"$profile_dir/createdAt\"",
    "printf '%s\\n' \"$now\" > \"$profile_dir/updatedAt\"",
    "printf '__OD_NETWORK_PROFILE_CREATED__=%s\\n' \"$profile_id\""
  ];
  return {
    id,
    profile,
    profileDirectory: `/var/lib/orbitdesk/network-profiles/${id}`,
    command: lines.join("\n")
  };
}

function buildNetworkProfilesListCommand() {
  return [
    "root='/var/lib/orbitdesk/network-profiles'",
    "printf '__OD_NETWORK_PROFILE_MARKER__\\n'",
    "if [ -L \"$root\" ]; then printf '%s\\n' 'OrbitDesk: profile directory contains symlink' >&2; exit 1; fi",
    "if [ -d \"$root\" ]; then",
    "  for dir in \"$root\"/np-*; do",
    "    [ -d \"$dir\" ] || continue",
    "    [ -L \"$dir\" ] && continue",
    "    id=${dir##*/}",
    "    printf '__OD_NETWORK_PROFILE_BEGIN__=%s\\n' \"$id\"",
    "    for key in name description backend interfaceName mode address prefix gateway dns createdAt updatedAt; do",
    "      value=''",
    "      [ -f \"$dir/$key\" ] && [ ! -L \"$dir/$key\" ] && value=$(cat \"$dir/$key\")",
    "      printf '%s=%s\\n' \"$key\" \"$value\"",
    "    done",
    "    printf '__OD_NETWORK_PROFILE_ITEM_END__\\n'",
    "  done",
    "fi",
    "printf '__OD_NETWORK_PROFILE_END__\\n'"
  ].join("\n");
}

function buildNetworkProfilesDeleteCommand(idInput) {
  const id = normalizeNetworkProfileId(idInput);
  return [
    "set -e",
    `root=${shellSingleQuote("/var/lib/orbitdesk/network-profiles")}`,
    `profile_dir=${shellSingleQuote(`/var/lib/orbitdesk/network-profiles/${id}`)}`,
    "if [ -L \"$root\" ] || [ -L \"$profile_dir\" ]; then printf '%s\\n' 'OrbitDesk: profile directory contains symlink' >&2; exit 1; fi",
    "if [ ! -d \"$profile_dir\" ]; then printf '%s\\n' 'OrbitDesk: network profile not found' >&2; exit 1; fi",
    "rm -rf \"$profile_dir\"",
    "printf '__OD_NETWORK_PROFILE_DELETED__=%s\\n' \"${profile_dir##*/}\""
  ].join("\n");
}

function buildRoutePolicyCommand(input = {}) {
  const routes = Array.isArray(input.routes) ? input.routes : [];
  if (!routes.length || routes.length > 64) {
    throw new Error("批量路由策略必须包含 1–64 条路由");
  }
  const normalized = routes.map((item) => normalizeRouteInput({
    ...item,
    action: item?.action || "add",
    persist: input.persist === true
  }));
  const seen = new Set();
  for (const route of normalized) {
    const key = `${route.destination}|${route.gateway}|${route.device}`;
    if (seen.has(key)) throw new Error(`批量路由策略包含重复路由：${route.destination}`);
    seen.add(key);
  }
  const mode = String(input.mode || "replace").trim().toLowerCase();
  if (!["replace", "append", "delete"].includes(mode)) {
    throw new Error("批量路由策略模式无效");
  }
  const commands = normalized.map((route) => buildRouteCommand({
    ...route,
    action: mode === "delete" ? "delete" : "add",
    persist: input.persist === true
  }));
  return {
    mode,
    routes: normalized,
    commands
  };
}

module.exports = {
  shellSingleQuote,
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
  parseHumanBytes,
  parseLoadAverage,
  parseMemoryInfo,
  parseSwapInfo,
  parseGpuInfo,
  buildOverviewCommand,
  parseOverview,
  buildStorageCommand,
  parseStorage,
  buildBlockDevicesCommand,
  parseBlockDevices,
  buildLvmInventoryCommand,
  parseLvmInventory,
  normalizeLvmDevice,
  normalizeLvmName,
  normalizeLvmActionRequest,
  buildLvmActionCommand,
  buildRoutingCommand,
  parseRoutingInfo,
  normalizeMountDevice,
  normalizeMountPoint,
  normalizeFilesystemType,
  normalizeMountOptions,
  normalizeSwapPath,
  normalizeSwapSizeMb,
  normalizeBackupId,
  buildMountCommand,
  buildUnmountCommand,
  buildSwapCreateCommand,
  buildSwapRemoveCommand,
  buildRollbackCommand,
  normalizeServiceUnit,
  normalizeServiceAction,
  buildServiceActionCommand,
  parseServiceAction,
  normalizeContainerId,
  normalizeContainerAction,
  normalizeContainerBatchIds,
  buildContainerActionCommand,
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
  createComposeSnapshotId,
  normalizeComposeSnapshotId,
  normalizeComposeSnapshotKind,
  buildComposeConfigReadCommand,
  parseComposeConfigRead,
  buildComposeSnapshotCreateCommand,
  parseComposeSnapshotCreate,
  buildComposeSnapshotListCommand,
  parseComposeSnapshotList,
  buildComposeSnapshotReadCommand,
  parseComposeSnapshotRead,
  buildComposeConfigDiffCommand,
  buildComposeConfigDiff,
  buildComposeSnapshotRestoreCommand,
  parseComposeSnapshotRestore,
  COMPOSE_CONFIG_LIMITS,
  COMPOSE_SNAPSHOT_ROOT,
  buildContainerInspectCommand,
  parseContainerInspect,
  normalizeNetworkConfigInput,
  normalizeRouteDestination,
  normalizeRouteGateway,
  normalizeRouteAction,
  normalizeRouteMetric,
  normalizeRouteInput,
  normalizeVlanInput,
  buildRouteCommand,
  buildVlanCommand,
  buildNetworkConfigStatusCommand,
  parseNetworkConfigStatus,
  buildNetworkConfigApplyCommand,
  buildNetworkConfigRollbackCommand,
  normalizeNetworkProfileId,
  normalizeNetworkProfile,
  networkProfileHash,
  parseNetworkProfiles,
  buildNetworkProfileCreateCommand,
  buildNetworkProfilesListCommand,
  buildNetworkProfilesDeleteCommand,
  buildRoutePolicyCommand
};
