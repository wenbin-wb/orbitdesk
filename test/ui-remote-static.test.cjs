const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

function loadRemoteTools() {
  const context = {
    window: {
      OrbitIcons: {
        get(name) {
          return `<svg data-icon="${name}"></svg>`;
        }
      },
      OrbitApi: {
        multiPost: async () => ({ ok: true }),
        pickFile: async () => ({ canceled: true }),
        chooseSavePath: async () => ({ canceled: true })
      },
      orbit: {
        openTerminal: async () => ({ ok: true }),
        sendTerminalInput: async () => true,
        resizeTerminal: async () => true,
        closeTerminal: async () => true,
        onTerminalData: () => () => {}
      }
    },
    document: {
      documentElement: { lang: "zh-CN" },
      querySelector: () => null
    },
    setTimeout,
    console
  };
  vm.createContext(context);
  vm.runInContext(
    fs.readFileSync(path.join(__dirname, "..", "src", "renderer", "remote-tools.js"), "utf8"),
    context,
    { filename: "remote-tools.js" }
  );
  return context.window.OrbitRemoteTools;
}

const machine = {
  id: "m1",
  name: "Demo",
  ip: "192.0.2.20",
  port: 22,
  userName: "ops"
};
const secondMachine = {
  ...machine,
  id: "m2",
  name: "Second"
};

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const tick = () => new Promise((resolve) => setTimeout(resolve, 10));

test("remote tools normalize paths and keep traversal within the chosen root", () => {
  const tools = loadRemoteTools();
  assert.equal(tools.normalizeRemotePath(" /srv//app/../logs/ "), "/srv/logs");
  assert.equal(tools.normalizeRemotePath("/../../etc"), "/etc");
  assert.equal(tools.parentRemotePath("/srv/logs"), "/srv");
  assert.equal(tools.parentRemotePath("/"), "/");
  assert.equal(tools.joinRemotePath("/srv/logs", "app.log"), "/srv/logs/app.log");
  assert.equal(tools.formatBytes(1536), "1.5 KB");
});

test("file mode loads, previews text, blocks binary preview and supports CRUD", async () => {
  const tools = loadRemoteTools();
  const calls = [];
  const api = {
    async multiPost(route, body) {
      calls.push({ route, body });
      if (route.endsWith("/list")) {
        return {
          ok: true,
          path: body.path,
          entries: [{
            name: "notes.txt",
            path: `${body.path}/notes.txt`,
            type: "file",
            size: 12,
            modified: "Dec 25 20:00"
          }]
        };
      }
      if (route.endsWith("/read")) {
        return {
          ok: true,
          remotePath: body.path,
          bytes: body.path.endsWith(".bin") ? 8 : 12,
          binary: body.path.endsWith(".bin"),
          encoding: body.path.endsWith(".bin") ? "base64" : "utf8",
          content: body.path.endsWith(".bin") ? "AAECAwQ=" : "hello remote"
        };
      }
      if (route.endsWith("/mkdir")) return { ok: true, path: body.path };
      if (route.endsWith("/rename")) return { ok: true, from: body.from, to: body.to };
      if (route.endsWith("/delete")) return { ok: true, path: body.path };
      return { ok: true };
    }
  };
  tools.open(machine, { mode: "files", path: "/srv", api });
  await new Promise((resolve) => setTimeout(resolve, 15));
  assert.equal(calls[0].route, "/node/files/list");
  assert.equal(calls[0].body.path, "/srv");
  assert.equal(tools.state.files.length, 1);

  await tools.openRemoteEntry({ path: "/srv/notes.txt", type: "file" });
  assert.equal(tools.state.preview.content, "hello remote");
  await tools.openRemoteEntry({ path: "/srv/data.bin", type: "file" });
  assert.equal(tools.state.preview.binary, true);
  assert.equal(calls.filter((call) => call.route.endsWith("/read")).length, 2);

  await tools.createRemoteDirectory("logs");
  const mkdirBody = calls.find((call) => call.route.endsWith("/mkdir")).body;
  assert.equal(mkdirBody.id, "m1");
  assert.equal(mkdirBody.path, "/srv/logs");
  await tools.renameRemotePath("/srv/notes.txt", "readme.md");
  const renameBody = calls.find((call) => call.route.endsWith("/rename")).body;
  assert.equal(renameBody.id, "m1");
  assert.equal(renameBody.from, "/srv/notes.txt");
  assert.equal(renameBody.to, "/srv/readme.md");
  await tools.deleteRemotePath("/srv/readme.md");
  const deleteBody = calls.find((call) => call.route.endsWith("/delete")).body;
  assert.equal(deleteBody.id, "m1");
  assert.equal(deleteBody.path, "/srv/readme.md");
});

test("failed lists preserve the error and retry, while empty lists stay distinct", async () => {
  const tools = loadRemoteTools();
  let fail = true;
  const api = {
    async multiPost(route, body) {
      if (fail) throw new Error("connection refused");
      return { ok: true, path: body.path, entries: [] };
    }
  };
  tools.open(machine, { mode: "files", path: "/srv", api });
  await new Promise((resolve) => setTimeout(resolve, 15));
  assert.equal(tools.state.loadFailed, true);
  assert.match(tools.state.fileError, /connection refused/);
  assert.equal(tools.state.remotePath, "/srv");
  fail = false;
  await tools.listRemote("/srv");
  assert.equal(tools.state.loadFailed, false);
  assert.equal(tools.state.fileError, "");
  assert.equal(tools.state.files.length, 0);
});

test("stale remote-tool responses cannot overwrite a newly opened machine", async () => {
  const tools = loadRemoteTools();
  const requests = [];
  const api = {
    multiPost(route, body) {
      const request = deferred();
      request.route = route;
      request.body = body;
      requests.push(request);
      return request.promise;
    }
  };
  tools.open(machine, { mode: "files", path: "/one", api });
  await tick();
  tools.open(secondMachine, { mode: "files", path: "/two", api });
  await tick();
  assert.equal(requests.length, 2);
  const firstList = requests.find((request) => request.body.id === "m1");
  const secondList = requests.find((request) => request.body.id === "m2");

  secondList.resolve({
    ok: true,
    path: "/two",
    entries: [{ name: "two.txt", path: "/two/two.txt", type: "file", size: 2 }]
  });
  await tick();
  assert.equal(tools.state.machine.id, "m2");
  assert.equal(tools.state.files[0].name, "two.txt");
  assert.equal(tools.state.busy, false);

  firstList.resolve({
    ok: true,
    path: "/one",
    entries: [{ name: "one.txt", path: "/one/one.txt", type: "file", size: 1 }]
  });
  await tick();
  assert.equal(tools.state.machine.id, "m2");
  assert.equal(tools.state.files[0].name, "two.txt");
  assert.equal(tools.state.remotePath, "/two");

  tools.open(machine, { mode: "terminal", api });
  const previewPromise = tools.openRemoteEntry({
    path: "/one/one.txt",
    type: "file",
    name: "one.txt"
  });
  await tick();
  const previewRequest = requests.find((request) => request.route.endsWith("/read"));
  tools.open(secondMachine, { mode: "terminal", api });
  previewRequest.resolve({
    ok: true,
    remotePath: "/one/one.txt",
    content: "stale preview"
  });
  await previewPromise;
  assert.equal(tools.state.machine.id, "m2");
  assert.equal(tools.state.preview, null);
  assert.equal(tools.state.busy, false);
});

test("a stale upload picker cannot upload or refresh a newly opened machine", async () => {
  const tools = loadRemoteTools();
  const picker = deferred();
  const uploads = [];
  const api = {
    multiPost(route, body) {
      if (route.endsWith("/upload")) {
        uploads.push(body);
        return Promise.resolve({ ok: true });
      }
      return Promise.resolve({ ok: true, path: body.path, entries: [] });
    },
    pickFile() {
      return picker.promise;
    }
  };
  tools.open(machine, { mode: "files", path: "/one", api });
  await tick();
  const pendingUpload = tools.uploadToRemote("/one");
  await tick();
  tools.open(secondMachine, { mode: "files", path: "/two", api });
  await tick();
  picker.resolve({
    canceled: false,
    name: "payload.txt",
    filePath: "/tmp/payload.txt"
  });
  await pendingUpload;
  await tick();
  assert.equal(uploads.length, 0);
  assert.equal(tools.state.machine.id, "m2");
  assert.equal(tools.state.remotePath, "/two");
  assert.equal(tools.state.busy, false);
});

test("remote tools use labels and explicit buttons instead of nested interactive markup", () => {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "remote-tools.js"),
    "utf8"
  );
  assert.doesNotMatch(source, /<button[^>]*class="remote-file-row"/);
  assert.doesNotMatch(source, /<span[^>]*role="button"/);
  assert.match(source, /class="remote-file-main"/);
  assert.match(source, /data-action="remote-mkdir"/);
  assert.match(source, /data-action="remote-rename"/);
  assert.match(source, /data-action="remote-delete"/);
  assert.match(source, /data-action="remote-retry"/);
  assert.match(source, /remote-binary-empty/);
  assert.match(source, /aria-label=/);
  assert.match(source, /This folder is empty/);
});

test("terminal exposes accessible font-size controls and visible focus styling", () => {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal.css"),
    "utf8"
  );
  assert.match(source, /data-terminal-action="font-smaller"/);
  assert.match(source, /data-terminal-action="font-larger"/);
  assert.match(source, /changeFontSize/);
  assert.match(source, /aria-label=/);
  assert.match(css, /--terminal-font-size/);
  assert.match(css, /\.terminal-screen:focus-within/);
  assert.doesNotMatch(css, /content: "[⧉⌫↻⏻⤢⌄]"/);
});
