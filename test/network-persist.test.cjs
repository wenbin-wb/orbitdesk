const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const test = require("node:test");
const {
  normalizeRouteInput,
  normalizeVlanInput,
  buildRouteCommand,
  buildVlanCommand,
  buildRollbackCommand
} = require("../src/remote-system.cjs");

function assertShellSyntax(command) {
  const result = spawnSync("/bin/sh", ["-n"], {
    input: command,
    encoding: "utf8"
  });
  assert.equal(result.status, 0, result.stderr);
}

test("route and VLAN inputs validate destinations, gateways, interfaces and ids", () => {
  assert.deepEqual(normalizeRouteInput({
    action: "add",
    destination: "10.10.0.0/16",
    gateway: "192.168.1.1",
    device: "eth0",
    metric: "100",
    persist: true
  }), {
    action: "add",
    destination: "10.10.0.0/16",
    gateway: "192.168.1.1",
    device: "eth0",
    metric: 100,
    persist: true
  });
  assert.equal(normalizeRouteInput({
    action: "delete",
    destination: "default",
    persist: false
  }).destination, "default");
  assert.throws(() => normalizeRouteInput({
    action: "add",
    destination: "not-a-cidr",
    gateway: "192.168.1.1"
  }));
  assert.throws(() => normalizeRouteInput({
    action: "add",
    destination: "10.10.0.0/16"
  }));
  assert.throws(() => normalizeRouteInput({
    action: "delete",
    destination: "10.10.0.0/16",
    device: "eth0;rm"
  }));
  assert.throws(() => normalizeRouteInput({
    action: "add",
    destination: "10.10.0.0/16",
    gateway: "192.168.1.1",
    persist: true
  }));
  assert.throws(() => normalizeRouteInput({
    action: "add",
    destination: "10.10.0.0/16",
    gateway: "2001:db8::1",
    device: "eth0",
    persist: false
  }));
  assert.deepEqual(normalizeVlanInput({
    action: "create",
    parent: "eth0",
    vlanId: "10"
  }), {
    action: "create",
    parent: "eth0",
    vlanId: 10,
    name: "odv10",
    connectionName: "orbitdesk-vlan-eth0-10"
  });
  assert.throws(() => normalizeVlanInput({ action: "create", parent: "eth0", vlanId: 0 }));
  assert.throws(() => normalizeVlanInput({ action: "delete", parent: "eth0;rm", vlanId: 10 }));
});

test("route builders generate safe temporary and persistent commands", () => {
  const temporary = buildRouteCommand({
    action: "add",
    destination: "10.10.0.0/16",
    gateway: "192.168.1.1",
    device: "eth0",
    metric: 100,
    persist: false
  });
  assertShellSyntax(temporary.command);
  assert.match(temporary.command, /ip route replace/);
  assert.match(temporary.command, /__OD_BACKEND__=temporary/);

  const persistent = buildRouteCommand({
    action: "add",
    destination: "10.10.0.0/16",
    gateway: "192.168.1.1",
    device: "eth0",
    metric: 100,
    persist: true
  });
  assertShellSyntax(persistent.command);
  assert.match(persistent.command, /nmcli connection modify/);
  assert.match(persistent.command, /\+ipv4\.routes/);
  assert.match(persistent.command, /networkctl reconfigure/);
  assert.match(persistent.command, /netplan generate/);
  assert.match(persistent.command, /network-networkmanager-route-/);
  assert.match(persistent.command, /network-systemd-networkd-route-/);
  assert.match(persistent.command, /network-netplan-route-/);

  const ipv6 = buildRouteCommand({
    action: "delete",
    destination: "2001:db8::/32",
    gateway: "2001:db8::1",
    device: "eth0",
    persist: true
  });
  assertShellSyntax(ipv6.command);
  assert.match(ipv6.command, /ipv6\.routes/);

  const onLink = buildRouteCommand({
    action: "add",
    destination: "10.20.0.0/16",
    device: "eth0",
    persist: true
  });
  assertShellSyntax(onLink.command);
  assert.match(onLink.command, /Scope=link/);
  assert.match(onLink.command, /scope: link/);
});

test("VLAN builders cover NetworkManager, systemd-networkd and netplan safely", () => {
  const create = buildVlanCommand({ action: "create", parent: "eth0", vlanId: 10 });
  assertShellSyntax(create.command);
  assert.match(create.command, /nmcli con add type vlan/);
  assert.match(create.command, /orbitdesk-vlan-eth0-10/);
  assert.match(create.command, /Name=odv10/);
  assert.match(create.command, /Kind=vlan/);
  assert.match(create.command, /VLAN=eth0/);
  assert.match(create.command, /90-orbitdesk-vlan-odv10\.yaml/);

  const remove = buildVlanCommand({ action: "delete", parent: "eth0", vlanId: 10 });
  assertShellSyntax(remove.command);
  assert.match(remove.command, /nmcli con delete/);
  assert.match(remove.command, /rm -f "\$netdev" "\$network"/);
  assert.match(remove.command, /rm -f "\$file"/);

  const rollback = buildRollbackCommand("network-systemd-networkd-eth0-20261228000000-abcdef.bak");
  assertShellSyntax(rollback.command);
  assert.match(rollback.command, /\/etc\/systemd\/network\/\*\/\*\.conf/);
});
