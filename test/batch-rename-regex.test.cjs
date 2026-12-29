const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const source = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "terminal-files.js"),
  "utf8"
);

function createRoot() {
  const listeners = new Map();
  return {
    innerHTML: "",
    listeners,
    addEventListener(type, handler) {
      if (!listeners.has(type)) listeners.set(type, handler);
    },
    removeEventListener() {},
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
    contains() {
      return true;
    }
  };
}

function loadFiles(api = { async multiPost() { return { ok: true }; } }) {
  const context = {
    window: {
      OrbitApi: api,
      localStorage: {
        getItem() {
          return null;
        },
        setItem() {},
        removeItem() {}
      }
    },
    document: {
      documentElement: { lang: "zh-CN" },
      getElementById: () => null,
      querySelector: () => null,
      createElement: () => ({ style: {}, select() {}, remove() {} }),
      body: { appendChild() {} }
    },
    navigator: { clipboard: { writeText: async () => {} } },
    console,
    setTimeout,
    clearTimeout,
    TextEncoder,
    Intl,
    URL
  };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "terminal-files.js" });
  const files = context.window.OrbitTerminalFiles;
  const root = createRoot();
  files.mount(root, { api, translate: (zh) => zh });
  files.reset({ id: "machine-a", name: "Node A" }, { path: "/srv" });
  return { files, root };
}

function fileEntry(name) {
  return {
    name,
    path: `/srv/${name}`,
    type: "file",
    size: 1
  };
}

test("regex batch rename applies global captures, case flags, $0/$& and Unicode", () => {
  const { files } = loadFiles();
  const entries = [
    fileEntry("IMG_001.JPG"),
    fileEntry("IMG_7.jpg"),
    fileEntry("notes.txt")
  ];
  files.state.entries = entries.slice();

  const sensitive = files.buildBatchRenamePlan({
    entries,
    mode: "regex",
    find: "^IMG_(\\d+)\\.JPG$",
    replace: "photo-$1.jpg",
    caseSensitive: true
  });
  assert.equal(sensitive.error, "");
  assert.deepEqual(
    sensitive.items.map((item) => [item.newName, item.status]),
    [
      ["photo-001.jpg", "ok"],
      ["IMG_7.jpg", "unchanged"],
      ["notes.txt", "unchanged"]
    ]
  );
  assert.equal(sensitive.changedCount, 1);
  assert.equal(sensitive.unchangedCount, 2);

  const insensitive = files.buildBatchRenamePlan({
    entries,
    mode: "regex",
    find: "^IMG_(\\d+)\\.JPG$",
    replace: "photo-$1.jpg",
    caseSensitive: false
  });
  assert.deepEqual(
    insensitive.items.map((item) => [item.newName, item.status]),
    [
      ["photo-001.jpg", "ok"],
      ["photo-7.jpg", "ok"],
      ["notes.txt", "unchanged"]
    ]
  );

  const fullMatch = files.buildBatchRenamePlan({
    entries: [fileEntry("IMG_42.JPG")],
    mode: "regex",
    find: "\\d+",
    replace: "<$0|$&>",
    caseSensitive: true
  });
  assert.equal(fullMatch.items[0].newName, "IMG_<42|42>.JPG");
  assert.equal(fullMatch.items[0].status, "ok");

  const globalMatch = files.buildBatchRenamePlan({
    entries: [fileEntry("a_b_c.txt")],
    mode: "regex",
    find: "_",
    replace: "-",
    caseSensitive: true
  });
  assert.equal(globalMatch.items[0].newName, "a-b-c.txt");

  const unicode = files.buildBatchRenamePlan({
    entries: [fileEntry("项目_α.txt")],
    mode: "regex",
    find: "^项目_(.+)\\.txt$",
    replace: "项目-$1-$0.dat",
    caseSensitive: true
  });
  assert.equal(unicode.items[0].newName, "项目-α-项目_α.txt.dat");
  assert.equal(unicode.items[0].status, "ok");

  const emptyPattern = files.buildBatchRenamePlan({
    entries,
    mode: "regex",
    find: "",
    replace: "anything",
    caseSensitive: true
  });
  assert.equal(emptyPattern.changedCount, 0);
  assert.equal(emptyPattern.unchangedCount, entries.length);
  assert.ok(emptyPattern.items.every((item) => item.status === "unchanged"));

  const missingOptionalCapture = files.buildBatchRenamePlan({
    entries: [fileEntry("IMG_12.JPG")],
    mode: "regex",
    find: "^IMG_(\\d+)(_raw)?\\.JPG$",
    replace: "$1-$2",
    caseSensitive: true
  });
  assert.equal(missingOptionalCapture.items[0].newName, "12-");
  assert.equal(missingOptionalCapture.items[0].status, "ok");

  const missingGroupNumber = files.buildBatchRenamePlan({
    entries: [fileEntry("IMG_12.JPG")],
    mode: "regex",
    find: "(IMG)_(\\d+)",
    replace: "$1-$2-$3",
    caseSensitive: true
  });
  assert.equal(missingGroupNumber.items[0].newName, "IMG-12-$3.JPG");
});

test("regex batch rename reports invalid expressions and validates results", () => {
  const { files } = loadFiles();
  const entries = [fileEntry("a1.txt"), fileEntry("a2.txt")];
  files.state.entries = entries.slice();
  const invalid = files.buildBatchRenamePlan({
    entries,
    mode: "regex",
    find: "[",
    replace: "x",
    caseSensitive: true
  });
  assert.match(invalid.error, /正则表达式无效/);
  assert.equal(invalid.changedCount, 0);
  assert.equal(invalid.conflictCount, 0);
  assert.equal(invalid.invalidCount, 0);
  assert.deepEqual(
    invalid.items.map((item) => item.status),
    ["unchanged", "unchanged"]
  );
  assert.deepEqual(
    invalid.items.map((item) => item.newName),
    ["a1.txt", "a2.txt"]
  );

  const emptyResult = files.buildBatchRenamePlan({
    entries: [fileEntry("a1.txt")],
    mode: "regex",
    find: "^.*$",
    replace: "",
    caseSensitive: true
  });
  assert.equal(emptyResult.items[0].status, "invalid");
  assert.equal(emptyResult.invalidCount, 1);

  const illegalSlash = files.buildBatchRenamePlan({
    entries: [fileEntry("a1.txt")],
    mode: "regex",
    find: "^(.+)$",
    replace: "nested/$1",
    caseSensitive: true
  });
  assert.equal(illegalSlash.items[0].status, "invalid");

  const dotName = files.buildBatchRenamePlan({
    entries: [fileEntry("a1.txt")],
    mode: "regex",
    find: "^.*$",
    replace: ".",
    caseSensitive: true
  });
  assert.equal(dotName.items[0].status, "invalid");

  const duplicate = files.buildBatchRenamePlan({
    entries,
    mode: "regex",
    find: "^a[12]\\.txt$",
    replace: "same.txt",
    caseSensitive: true
  });
  assert.equal(duplicate.items[0].status, "ok");
  assert.equal(duplicate.items[1].status, "conflict");
  assert.equal(duplicate.conflictCount, 1);

  const occupiedEntries = [fileEntry("report.txt"), fileEntry("summary.txt")];
  files.state.entries = occupiedEntries.slice();
  const occupied = files.buildBatchRenamePlan({
    entries: [occupiedEntries[0]],
    mode: "regex",
    find: "^report\\.txt$",
    replace: "summary.txt",
    caseSensitive: true
  });
  assert.equal(occupied.items[0].status, "conflict");
});

test("normal replace templates expand name, extension, index and escaped braces", () => {
  const { files } = loadFiles();
  const renameAll = files.buildBatchRenamePlan({
    entries: [fileEntry("photo.jpg")],
    mode: "replace",
    find: "photo.jpg",
    replace: "{name}-v{index}{ext}",
    caseSensitive: true
  });
  assert.equal(renameAll.items[0].newName, "photo-v1.jpg");
  assert.equal(renameAll.items[0].status, "ok");

  const indexedEntries = [
    fileEntry("photo.jpg"),
    fileEntry("keep.txt"),
    fileEntry("new.tmp")
  ];
  files.state.entries = indexedEntries.slice();
  const indexed = files.buildBatchRenamePlan({
    entries: indexedEntries,
    mode: "replace",
    find: ".tmp",
    replace: "-{index}{ext}",
    caseSensitive: true
  });
  assert.deepEqual(
    indexed.items.map((item) => [item.newName, item.status]),
    [
      ["photo.jpg", "unchanged"],
      ["keep.txt", "unchanged"],
      ["new-3.tmp", "ok"]
    ]
  );

  const noExtension = files.buildBatchRenamePlan({
    entries: [fileEntry("README")],
    mode: "replace",
    find: "README",
    replace: "{name}{ext}",
    caseSensitive: true
  });
  assert.equal(noExtension.items[0].newName, "README");
  assert.equal(noExtension.items[0].status, "unchanged");

  const escaped = files.buildBatchRenamePlan({
    entries: [fileEntry("raw.txt")],
    mode: "replace",
    find: "raw.txt",
    replace: "{{name}}-{index}",
    caseSensitive: true
  });
  assert.equal(escaped.items[0].newName, "{name}-1");
  assert.equal(escaped.items[0].status, "ok");

  const legacy = files.buildBatchRenamePlan({
    entries: [fileEntry("a.txt")],
    mode: "replace",
    find: "a",
    replace: "$&-$1",
    caseSensitive: true
  });
  assert.equal(legacy.items[0].newName, "$&-$1.txt");

  const legacyInsensitive = files.buildBatchRenamePlan({
    entries: [fileEntry("A.txt")],
    mode: "replace",
    find: "a",
    replace: "$&",
    caseSensitive: false
  });
  assert.equal(legacyInsensitive.items[0].newName, "$&.txt");

  const unknownBraces = files.buildBatchRenamePlan({
    entries: [fileEntry("a.txt")],
    mode: "replace",
    find: "a",
    replace: "{other}",
    caseSensitive: true
  });
  assert.equal(unknownBraces.items[0].newName, "{other}.txt");

  const invalidTemplate = files.buildBatchRenamePlan({
    entries: [fileEntry("a.txt")],
    mode: "replace",
    find: "a.txt",
    replace: "{name}/{ext}",
    caseSensitive: true
  });
  assert.equal(invalidTemplate.items[0].status, "invalid");
});

test("batch rename dialog exposes regex/template guidance and blocks invalid regex submission", async () => {
  const calls = [];
  const entries = [fileEntry("IMG_1.JPG"), fileEntry("notes.txt")];
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path, entries: [] };
      }
      return { ok: true };
    }
  };
  const { files, root } = loadFiles(api);
  files.state.entries = entries.slice();
  files.state.selectedPaths = new Set(entries.map((entry) => entry.path));
  files.openBatchRenameDialog();
  assert.equal(files.state.dialog.type, "batch-rename");
  assert.equal(files.state.dialog.mode, "replace");
  assert.match(root.innerHTML, /\{name\}/);
  assert.match(root.innerHTML, /\{index\}/);
  assert.match(root.innerHTML, /\{\{name\}\}/);
  assert.match(root.innerHTML, /value="regex"/);
  assert.match(root.innerHTML, /正则表达式/);

  const change = root.listeners.get("change");
  const modeField = {
    dataset: { tfBatchField: "mode" },
    closest(selector) {
      return selector === "[data-tf-batch-field]" ? modeField : null;
    },
    value: "regex"
  };
  change({ target: modeField });
  assert.equal(files.state.dialog.mode, "regex");
  assert.match(root.innerHTML, /\$0/);
  assert.match(root.innerHTML, /\$1/);
  assert.match(root.innerHTML, /匹配正则/);

  const input = root.listeners.get("input");
  const setField = (field, value) => {
    const target = {
      dataset: { tfBatchField: field },
      closest(selector) {
        return selector === "[data-tf-batch-field]" ? target : null;
      },
      value
    };
    input({ target });
  };
  setField("find", "[");
  setField("replace", "photo-$1.jpg");
  files.render();
  assert.match(root.innerHTML, /正则表达式无效/);
  assert.match(
    root.innerHTML,
    /<button[^>]*data-tf-batch-submit[^>]*disabled/
  );
  const callsBeforeInvalidSubmit = calls.length;
  await files.submitDialog({ elements: {} });
  assert.equal(calls.length, callsBeforeInvalidSubmit);
  assert.match(files.state.dialogError, /正则表达式无效/);
  assert.equal(files.state.dialog.type, "batch-rename");

  setField("find", "^IMG_(\\d+)\\.JPG$");
  setField("replace", "photo-$1.jpg");
  files.render();
  assert.match(root.innerHTML, /photo-1\.jpg/);
  assert.doesNotMatch(
    root.innerHTML,
    /<button[^>]*data-tf-batch-submit[^>]*disabled/
  );
  await files.submitDialog({ elements: {} });
  const renames = calls.filter((call) => call.route === "/node/files/rename");
  assert.deepEqual(
    renames.map((call) => ({ ...call.payload })),
    [{
      id: "machine-a",
      from: "/srv/IMG_1.JPG",
      to: "/srv/photo-1.jpg"
    }]
  );
  assert.equal(files.state.dialog, null);

  assert.match(source, /value="regex"/);
  assert.match(source, /正则表达式无效/);
  assert.match(source, /BATCH_RENAME_TEMPLATE_TOKEN/);
  assert.match(source, /plan\.error/);
});
