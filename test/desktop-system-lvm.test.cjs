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
      OrbitIcons: { get: () => "" },
      localStorage: {
        getItem: () => null,
        setItem: () => {},
        removeItem: () => {}
      }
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

function createHost() {
  const listeners = new Map();
  return {
    innerHTML: "",
    isConnected: true,
    addEventListener(type, handler) {
      listeners.set(type, handler);
    },
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
    listeners
  };
}

function baseContext(api, overrides = {}) {
  return {
    api,
    icon: () => "",
    t: (zh) => zh,
    notify: () => {},
    machineId: "node-lvm",
    confirm: () => true,
    isCurrent: () => true,
    ...overrides
  };
}

function flush() {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeInventory(overrides = {}) {
  return {
    ok: true,
    availableTools: {
      pvs: true,
      vgs: true,
      lvs: true,
      cryptsetup: true,
      blockdev: true,
      lsblk: true
    },
    pvs: [
      { device: "/dev/sdb", vg: "data_vg", sizeBytes: 2147483648, freeBytes: 1073741824, attr: "a--" },
      { device: "/dev/sdc", vg: "", sizeBytes: 1073741824, freeBytes: 1073741824, attr: "a--" }
    ],
    vgs: [
      { name: "data_vg", pvCount: 1, lvCount: 1, sizeBytes: 2147483648, freeBytes: 1073741824, attr: "wz--n-" }
    ],
    lvs: [
      { name: "work", vg: "data_vg", path: "/dev/data_vg/work", sizeBytes: 1073741824, dataPercent: 42.5, attr: "-wi-a-----" }
    ],
    luks: [
      { kind: "device", name: "sdd", path: "/dev/sdd", parent: "", sizeBytes: 536870912, fstype: "crypto_luks", mountpoints: [] },
      { kind: "mapping", name: "secure", path: "/dev/mapper/secure", parent: "sdd", sizeBytes: 536870912, fstype: "ext4", mountpoints: [] }
    ],
    mounts: [],
    warnings: [],
    ...overrides
  };
}

function makeApi(calls, options = {}) {
  const lvmQueue = Array.isArray(options.lvmResponses)
    ? [...options.lvmResponses]
    : null;
  return {
    multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/system/storage") {
        return Promise.resolve({
          mounts: [],
          swap: { totalBytes: 0, usedBytes: 0, freeBytes: 0 },
          swapDevices: [],
          backups: []
        });
      }
      if (route === "/node/system/blockDevices") {
        return Promise.resolve({
          ok: true,
          devices: options.blockDevices || [
            { name: "/dev/sdb1", type: "part", sizeBytes: 1024 },
            { name: "sdd", type: "disk", sizeBytes: 1024 }
          ]
        });
      }
      if (route === "/node/system/lvm") {
        const next = lvmQueue && lvmQueue.length
          ? lvmQueue.shift()
          : (options.lvm || makeInventory());
        return typeof next === "function"
          ? next(payload)
          : Promise.resolve(next);
      }
      if (route === "/node/system/lvmAction") {
        return options.onLvmAction
          ? options.onLvmAction(payload)
          : Promise.resolve({ ok: true, action: payload.action });
      }
      return Promise.resolve({});
    }
  };
}

function clickTarget(selector, dataset = {}) {
  const target = {
    dataset,
    closest(candidate) {
      return candidate === selector ? target : null;
    }
  };
  return { target };
}

function lvmForm(elements = {}) {
  const form = {
    elements: {
      action: { value: "lvCreate" },
      device: { value: "" },
      vg: { value: "" },
      lv: { value: "" },
      name: { value: "" },
      devices: { value: "" },
      sizeMiB: { value: "1024" },
      resizeFilesystem: { checked: false },
      mappingName: { value: "" },
      confirm: { checked: false },
      ...elements
    },
    closest(selector) {
      return selector === "[data-od-lvm-form]" ? form : null;
    }
  };
  return {
    form,
    event: {
      target: form,
      defaultPrevented: false,
      preventDefault() {
        this.defaultPrevented = true;
      }
    }
  };
}

test("LVM UI data normalization filters unsafe and malformed inventory fields", () => {
  const system = loadSystemModule();
  const normalized = system.normalizeLvmUiData({
    availableTools: { pvs: 1, lvs: true, cryptsetup: true, swapon: true },
    pvs: [null, "bad", { device: "/dev/sdb" }],
    vgs: [{ name: "vg0" }],
    warnings: [" warning ", 42, ""]
  });
  assert.equal(normalized.ok, true);
  assert.equal(normalized.availableTools.pvs, false);
  assert.equal(normalized.availableTools.lvs, true);
  assert.equal(normalized.availableTools.cryptsetup, true);
  assert.equal("swapon" in normalized.availableTools, false);
  assert.equal(normalized.pvs.length, 1);
  assert.equal(normalized.pvs[0].device, "/dev/sdb");
  assert.deepEqual(Array.from(normalized.warnings), ["warning", "42"]);
  const empty = system.normalizeLvmUiData(null);
  assert.equal(empty.ok, true);
  assert.equal(empty.availableTools.cryptsetup, false);
  assert.equal(empty.pvs.length, 0);
});

test("storage panel loads LVM inventory, shows tool limits, and refreshes both endpoints", async () => {
  const system = loadSystemModule();
  const calls = [];
  const lvm = makeInventory({
    availableTools: {
      pvs: true,
      vgs: true,
      lvs: true,
      cryptsetup: false,
      blockdev: true,
      lsblk: true
    },
    warnings: [
      "远端缺少 cryptsetup，LUKS 写入操作不可用",
      "自定义 LVM 提示"
    ]
  });
  const api = makeApi(calls, { lvm });
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, { tab: "storage" }));
  await flush();
  assert.equal(calls.some((call) => call.route === "/node/system/lvm"), true);
  assert.match(host.innerHTML, /物理卷 PV/);
  assert.match(host.innerHTML, /卷组 VG/);
  assert.match(host.innerHTML, /逻辑卷 LV/);
  assert.match(host.innerHTML, /LUKS 加密卷/);
  assert.match(host.innerHTML, /data_vg/);
  assert.match(host.innerHTML, /\/dev\/data_vg\/work|work/);
  assert.match(host.innerHTML, /\/dev\/mapper\/secure/);
  assert.match(host.innerHTML, /<datalist id="od-lvm-device-list">.*\/dev\/sdb1/s);
  assert.match(host.innerHTML, /远端缺少 cryptsetup，LUKS 格式化\/打开\/关闭不可用。/);
  assert.match(host.innerHTML, /自定义 LVM 提示/);
  assert.equal((host.innerHTML.match(/远端缺少 cryptsetup/g) || []).length, 1);
  assert.match(host.innerHTML, /<option value="luksFormat"[^>]*disabled>/);
  assert.doesNotMatch(host.innerHTML, /<option value="lvCreate"[^>]*disabled>/);
  assert.match(host.innerHTML, /data-od-lvm-fill-action="luksFormat"[^>]*disabled/);

  const lvmBefore = calls.filter((call) => call.route === "/node/system/lvm").length;
  host.listeners.get("click")(clickTarget("[data-od-lvm-refresh]"));
  await flush();
  assert.equal(
    calls.filter((call) => call.route === "/node/system/lvm").length,
    lvmBefore + 1
  );

  const storageBefore = calls.filter((call) => call.route === "/node/system/storage").length;
  const lvmBeforeHeader = calls.filter((call) => call.route === "/node/system/lvm").length;
  host.listeners.get("click")(clickTarget("[data-od-sys-action]", {
    odSysAction: "refresh-storage"
  }));
  await flush();
  assert.equal(
    calls.filter((call) => call.route === "/node/system/storage").length,
    storageBefore + 1
  );
  assert.equal(
    calls.filter((call) => call.route === "/node/system/lvm").length,
    lvmBeforeHeader + 1
  );
  cleanup();
});

test("missing LVM and cryptsetup tools disable all write actions with empty states", async () => {
  const system = loadSystemModule();
  const calls = [];
  const api = makeApi(calls, {
    lvm: makeInventory({
      availableTools: {
        pvs: false,
        vgs: false,
        lvs: false,
        cryptsetup: false,
        blockdev: false,
        lsblk: true
      },
      pvs: [],
      vgs: [],
      lvs: [],
      luks: [],
      warnings: ["LVM 命令行工具不完整，已使用 lsblk 只读兜底"]
    }),
    blockDevices: []
  });
  const host = createHost();
  const cleanup = system.mountPanel({ data: {} }, host, baseContext(api, { tab: "storage" }));
  await flush();
  assert.match(host.innerHTML, /没有物理卷/);
  assert.match(host.innerHTML, /没有卷组/);
  assert.match(host.innerHTML, /没有逻辑卷/);
  assert.match(host.innerHTML, /未检测到 LUKS 设备或映射/);
  assert.match(host.innerHTML, /未检测到完整 LVM 工具/);
  assert.equal((host.innerHTML.match(/LVM 命令行工具不完整/g) || []).length, 0);
  const submitMatch = host.innerHTML.match(
    /<button class="od-btn od-btn-primary od-btn-sm" type="submit"[^>]*>/
  );
  assert.ok(submitMatch);
  assert.match(submitMatch[0], /disabled/);
  for (const action of ["pvCreate", "vgCreate", "lvCreate", "luksFormat", "luksOpen", "luksClose"]) {
    assert.match(
      host.innerHTML,
      new RegExp(`<option value="${action}"[^>]*disabled>`)
    );
  }
  cleanup();
});

test("quick destructive actions require confirmation and post confirmed payloads", async () => {
  const system = loadSystemModule();
  const calls = [];
  const notifications = [];
  const api = makeApi(calls, { lvm: makeInventory() });
  const host = createHost();
  let allowConfirm = false;
  const confirmations = [];
  const cleanup = system.mountPanel(
    { data: {} },
    host,
    baseContext(api, {
      tab: "storage",
      confirm: (message) => {
        confirmations.push(message);
        return allowConfirm;
      },
      notify: (message, kind) => notifications.push({ message, kind })
    })
  );
  await flush();

  host.listeners.get("click")(clickTarget("[data-od-lvm-quick-action]", {
    odLvmQuickAction: "pvRemove",
    odLvmDevice: "/dev/sdc"
  }));
  assert.equal(confirmations.length, 1);
  assert.equal(calls.some((call) => call.route === "/node/system/lvmAction"), false);

  allowConfirm = true;
  host.listeners.get("click")(clickTarget("[data-od-lvm-quick-action]", {
    odLvmQuickAction: "lvRemove",
    odLvmVg: "data_vg",
    odLvmLv: "work"
  }));
  await flush();
  const lvRemove = calls.find((call) => call.route === "/node/system/lvmAction");
  assert.ok(lvRemove);
  assert.equal(lvRemove.payload.id, "node-lvm");
  assert.equal(lvRemove.payload.confirm, true);
  assert.equal(lvRemove.payload.action, "lvRemove");
  assert.equal(lvRemove.payload.vg, "data_vg");
  assert.equal(lvRemove.payload.lv, "work");
  assert.equal(lvRemove.payload.passphrase, undefined);
  assert.equal(notifications.some((item) => /已完成/.test(item.message)), true);
  cleanup();
});

test("LVM fill actions preserve safe fields, reset confirmation, and never store passphrases", async () => {
  const system = loadSystemModule();
  const calls = [];
  const api = makeApi(calls, { lvm: makeInventory() });
  const host = createHost();
  let focused = 0;
  host.querySelector = () => ({ focus() { focused += 1; } });
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, { tab: "storage" }));
  await flush();

  host.listeners.get("click")(clickTarget("[data-od-lvm-fill-action]", {
    odLvmFillAction: "luksFormat",
    odLvmDevice: "/dev/sdd"
  }));
  await flush();
  let state = win.data.systemCenter.lvmForm;
  assert.equal(state.action, "luksFormat");
  assert.equal(state.device, "/dev/sdd");
  assert.equal(state.confirm, false);
  assert.equal(Object.prototype.hasOwnProperty.call(state, "passphrase"), false);
  assert.ok(focused >= 1);
  assert.match(host.innerHTML, /<option value="luksFormat"[^>]*selected/);
  assert.match(host.innerHTML, /list="od-lvm-device-list"/);
  assert.match(host.innerHTML, /type="password" name="passphrase" value=""/);

  const { form } = lvmForm({
    action: { value: "luksFormat" },
    device: { value: "/dev/sdd" },
    passphrase: { value: "super-secret-pass" },
    confirm: { checked: true }
  });
  host.listeners.get("input")({
    target: {
      closest: (selector) => selector === "[data-od-lvm-form]" ? form : null
    }
  });
  state = win.data.systemCenter.lvmForm;
  assert.equal(state.device, "/dev/sdd");
  assert.equal(state.confirm, true);
  assert.equal(JSON.stringify(state).includes("super-secret-pass"), false);
  assert.equal(Object.prototype.hasOwnProperty.call(state, "passphrase"), false);

  form.elements.action.value = "lvCreate";
  host.listeners.get("change")({
    target: {
      value: "lvCreate",
      closest: (selector) => selector === "[data-od-lvm-form]" ? form : null,
      matches: (selector) => selector === "[data-od-lvm-action-select]"
    }
  });
  state = win.data.systemCenter.lvmForm;
  assert.equal(state.action, "lvCreate");
  assert.equal(state.device, "/dev/sdd");
  assert.equal(state.confirm, false);
  assert.match(host.innerHTML, /<option value="lvCreate"[^>]*selected/);
  cleanup();
});

test("LV create and extend validate confirmation, avoid duplicate submit, and post correct payloads", async () => {
  const system = loadSystemModule();
  const calls = [];
  const notifications = [];
  const pending = deferred();
  let actionCalls = 0;
  const api = makeApi(calls, {
    lvm: makeInventory(),
    onLvmAction(payload) {
      actionCalls += 1;
      if (actionCalls === 1) return pending.promise;
      return Promise.resolve({ ok: true, action: payload.action });
    }
  });
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(
    win,
    host,
    baseContext(api, {
      tab: "storage",
      notify: (message, kind) => notifications.push({ message, kind })
    })
  );
  await flush();

  const unconfirmed = lvmForm({
    action: { value: "lvCreate" },
    vg: { value: "data_vg" },
    lv: { value: "newvol" },
    sizeMiB: { value: "512" },
    confirm: { checked: false }
  });
  await host.listeners.get("submit")(unconfirmed.event);
  assert.equal(actionCalls, 0);
  assert.match(win.data.systemCenter.lvmError, /勾选/);
  assert.match(host.innerHTML, /请先勾选确认执行上述 LVM\/LUKS 操作/);

  const create = lvmForm({
    action: { value: "lvCreate" },
    vg: { value: "data_vg" },
    lv: { value: "newvol" },
    sizeMiB: { value: "512" },
    confirm: { checked: true }
  });
  const first = host.listeners.get("submit")(create.event);
  await flush();
  assert.equal(actionCalls, 1);
  assert.equal(win.data.systemCenter.lvmBusy, "lvCreate");
  await host.listeners.get("submit")(create.event);
  await flush();
  assert.equal(actionCalls, 1);
  const createCall = calls.find(
    (call) => call.route === "/node/system/lvmAction" && call.payload.action === "lvCreate"
  );
  assert.deepEqual(
    JSON.parse(JSON.stringify(createCall.payload)),
    {
      id: "node-lvm",
      confirm: true,
      action: "lvCreate",
      vg: "data_vg",
      lv: "newvol",
      sizeMiB: 512
    }
  );
  pending.resolve({ ok: true, action: "lvCreate" });
  await first;
  await flush();
  assert.equal(win.data.systemCenter.lvmBusy, "");
  assert.equal(win.data.systemCenter.lvmForm.confirm, false);
  assert.match(win.data.systemCenter.lvmResult, /创建逻辑卷.*已完成/);
  assert.equal(notifications.some((item) => item.kind === "success"), true);

  const extend = lvmForm({
    action: { value: "lvExtend" },
    vg: { value: "data_vg" },
    lv: { value: "work" },
    sizeMiB: { value: "128" },
    resizeFilesystem: { checked: true },
    confirm: { checked: true }
  });
  await host.listeners.get("submit")(extend.event);
  await flush();
  const extendCall = calls.find(
    (call) => call.route === "/node/system/lvmAction" && call.payload.action === "lvExtend"
  );
  assert.ok(extendCall);
  assert.deepEqual(
    JSON.parse(JSON.stringify(extendCall.payload)),
    {
      id: "node-lvm",
      confirm: true,
      action: "lvExtend",
      vg: "data_vg",
      lv: "work",
      sizeMiB: 128,
      resizeFilesystem: true
    }
  );
  cleanup();
});

test("LUKS format and open clear transient passphrases, validate them, and surface action errors", async () => {
  const system = loadSystemModule();
  const calls = [];
  let failAction = false;
  const api = makeApi(calls, {
    lvm: makeInventory(),
    onLvmAction(payload) {
      if (failAction) {
        return Promise.resolve({ ok: false, action: payload.action, error: "cryptsetup failed" });
      }
      return Promise.resolve({ ok: true, action: payload.action });
    }
  });
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, { tab: "storage" }));
  await flush();

  const shortPass = lvmForm({
    action: { value: "luksFormat" },
    device: { value: "/dev/sdd" },
    passphrase: { value: "short" },
    confirm: { checked: true }
  });
  await host.listeners.get("submit")(shortPass.event);
  assert.equal(calls.some((call) => call.route === "/node/system/lvmAction"), false);
  assert.match(win.data.systemCenter.lvmError, /8–1024/);
  assert.equal(shortPass.form.elements.passphrase.value, "");
  assert.equal(
    JSON.stringify(win.data.systemCenter.lvmForm).includes("short"),
    false
  );

  const format = lvmForm({
    action: { value: "luksFormat" },
    device: { value: "/dev/sdd" },
    passphrase: { value: "correct horse battery" },
    confirm: { checked: true }
  });
  await host.listeners.get("submit")(format.event);
  await flush();
  const formatCall = calls.find(
    (call) => call.route === "/node/system/lvmAction" && call.payload.action === "luksFormat"
  );
  assert.ok(formatCall);
  assert.equal(formatCall.payload.confirm, true);
  assert.equal(formatCall.payload.device, "/dev/sdd");
  assert.equal(formatCall.payload.passphrase, "correct horse battery");
  assert.equal(format.form.elements.passphrase.value, "");
  assert.equal(
    JSON.stringify(win.data.systemCenter.lvmForm).includes("correct horse battery"),
    false
  );
  assert.equal(
    Object.prototype.hasOwnProperty.call(win.data.systemCenter.lvmForm, "passphrase"),
    false
  );

  const open = lvmForm({
    action: { value: "luksOpen" },
    device: { value: "/dev/sdd" },
    mappingName: { value: "secure" },
    passphrase: { value: "12345678" },
    confirm: { checked: true }
  });
  await host.listeners.get("submit")(open.event);
  await flush();
  const openCall = calls.find(
    (call) => call.route === "/node/system/lvmAction" && call.payload.action === "luksOpen"
  );
  assert.ok(openCall);
  assert.equal(openCall.payload.mappingName, "secure");
  assert.equal(openCall.payload.passphrase, "12345678");
  assert.equal(open.form.elements.passphrase.value, "");
  assert.equal(
    JSON.stringify(win.data.systemCenter).includes("12345678"),
    false
  );

  failAction = true;
  const close = lvmForm({
    action: { value: "luksClose" },
    mappingName: { value: "secure" },
    confirm: { checked: true }
  });
  await host.listeners.get("submit")(close.event);
  await flush();
  assert.equal(win.data.systemCenter.lvmBusy, "");
  assert.match(win.data.systemCenter.lvmError, /cryptsetup failed/);
  assert.match(host.innerHTML, /cryptsetup failed/);
  cleanup();
});

test("missing cryptsetup prevents LUKS submissions even if the form is invoked directly", async () => {
  const system = loadSystemModule();
  const calls = [];
  const api = makeApi(calls, {
    lvm: makeInventory({
      availableTools: {
        pvs: true,
        vgs: true,
        lvs: true,
        cryptsetup: false,
        blockdev: true,
        lsblk: true
      }
    })
  });
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, { tab: "storage" }));
  await flush();
  const submit = lvmForm({
    action: { value: "luksFormat" },
    device: { value: "/dev/sdd" },
    passphrase: { value: "valid-passphrase" },
    confirm: { checked: true }
  });
  await host.listeners.get("submit")(submit.event);
  assert.equal(calls.some((call) => call.route === "/node/system/lvmAction"), false);
  assert.match(win.data.systemCenter.lvmError, /cryptsetup/);
  assert.match(host.innerHTML, /远端缺少 cryptsetup/);
  cleanup();
});

test("LVM request sequence ignores stale refresh responses and cleanup cancels pending loads", async () => {
  const system = loadSystemModule();
  const first = deferred();
  const second = deferred();
  const calls = [];
  const api = makeApi(calls, { lvmResponses: [first.promise, second.promise] });
  const host = createHost();
  const win = { data: {} };
  const cleanup = system.mountPanel(win, host, baseContext(api, { tab: "storage" }));
  await flush();
  assert.equal(calls.filter((call) => call.route === "/node/system/lvm").length, 1);

  host.listeners.get("click")(clickTarget("[data-od-lvm-refresh]"));
  await flush();
  assert.equal(calls.filter((call) => call.route === "/node/system/lvm").length, 2);

  second.resolve(makeInventory({
    lvs: [{ name: "fresh-lv", vg: "data_vg", path: "/dev/data_vg/fresh-lv", sizeBytes: 1024, dataPercent: 1, attr: "" }]
  }));
  await flush();
  first.resolve(makeInventory({
    lvs: [{ name: "stale-lv", vg: "data_vg", path: "/dev/data_vg/stale-lv", sizeBytes: 1024, dataPercent: 1, attr: "" }]
  }));
  await flush();
  assert.equal(win.data.systemCenter.lvm.data.lvs[0].name, "fresh-lv");
  assert.match(host.innerHTML, /fresh-lv/);
  assert.doesNotMatch(host.innerHTML, /stale-lv/);
  cleanup();

  const pending = deferred();
  const pendingCalls = [];
  const pendingApi = makeApi(pendingCalls, { lvmResponses: [pending.promise] });
  const pendingHost = createHost();
  const pendingWin = { data: {} };
  const pendingCleanup = system.mountPanel(
    pendingWin,
    pendingHost,
    baseContext(pendingApi, { tab: "storage" })
  );
  await flush();
  pendingCleanup();
  pending.resolve(makeInventory({
    lvs: [{ name: "after-unmount", vg: "data_vg", path: "/dev/data_vg/after-unmount", sizeBytes: 1024, dataPercent: 1, attr: "" }]
  }));
  await flush();
  assert.equal(Boolean(pendingWin.data.systemCenter.lvm?.data), false);
});

test("desktop system LVM source and styles wire inventory, forms, and responsive cards", () => {
  const js = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "desktop-system.css"),
    "utf8"
  );
  for (const token of [
    "/node/system/lvm",
    "/node/system/lvmAction",
    "data-od-lvm-form",
    "data-od-lvm-action-select",
    "list=\"od-lvm-device-list\"",
    "delete store.lvmForm.passphrase",
    "lvmRequestSeq"
  ]) {
    assert.match(js, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }
  for (const token of [
    ".od-lvm-section",
    ".od-lvm-overview",
    ".od-lvm-card",
    ".od-lvm-table",
    ".od-lvm-empty",
    ".od-lvm-form",
    ".od-lvm-form-head",
    ".od-lvm-action-select",
    ".od-lvm-fields",
    ".od-lvm-field",
    ".od-lvm-field.is-wide"
  ]) {
    assert.match(css, new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") + "\\s*\\{"));
  }
});
