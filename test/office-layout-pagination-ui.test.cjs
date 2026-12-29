const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const rendererSource = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "terminal-files.js"),
  "utf8"
);
const rendererCss = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "terminal-files.css"),
  "utf8"
);

function createRoot() {
  const listeners = new Map();
  return {
    innerHTML: "",
    addEventListener(type, listener) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(listener);
    },
    removeEventListener(type, listener) {
      listeners.get(type)?.delete(listener);
    },
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
    contains() {
      return true;
    },
    clickAction(action, dataset = {}) {
      const button = {
        dataset: {
          tfAction: action,
          ...dataset
        }
      };
      for (const listener of listeners.get("click") || []) {
        listener({
          target: {
            closest(selector) {
              return selector === "[data-tf-action]" ? button : null;
            }
          },
          preventDefault() {},
          stopPropagation() {}
        });
      }
    },
    change(target) {
      for (const listener of listeners.get("change") || []) {
        listener({ target });
      }
    },
    keydown(key, target = { matches: () => false, closest: () => null }) {
      let prevented = false;
      for (const listener of listeners.get("keydown") || []) {
        listener({
          key,
          target,
          metaKey: false,
          ctrlKey: false,
          shiftKey: false,
          altKey: false,
          isComposing: false,
          preventDefault() {
            prevented = true;
          },
          stopPropagation() {}
        });
      }
      return prevented;
    }
  };
}

function loadFiles(api) {
  const context = {
    window: {
      OrbitApi: api,
      localStorage: {
        getItem: () => null,
        setItem() {},
        removeItem() {}
      },
      addEventListener() {},
      removeEventListener() {},
      requestAnimationFrame: (callback) => setTimeout(callback, 0)
    },
    document: {
      documentElement: { lang: "zh-CN" },
      activeElement: null,
      getElementById: () => null,
      querySelector: () => null,
      createElement: () => ({ style: {}, select() {}, remove() {} }),
      body: { appendChild() {} }
    },
    navigator: {},
    console,
    setTimeout,
    clearTimeout,
    TextEncoder,
    Intl
  };
  context.window.window = context.window;
  context.window.document = context.document;
  vm.createContext(context);
  vm.runInContext(rendererSource, context, { filename: "terminal-files.js" });
  const files = context.window.OrbitTerminalFiles;
  const root = createRoot();
  files.mount(root, {
    api,
    translate: (zh) => zh
  });
  files.reset({ id: "machine-a", name: "Node A" });
  return { files, root };
}

function pagedLayout() {
  const makePages = (prefix, count) =>
    Array.from({ length: count }, (_, index) => ({
      number: index + 1,
      html: `<div class="od-doc-paragraph">${prefix} page ${index + 1} unique</div>${index === 0 ? '<figure class="od-layout-chart" data-chart-kind="bar"><figcaption>Chart on first page</figcaption><svg viewBox="0 0 480 240"></svg></figure>' : ""}`
    }));
  return {
    ok: true,
    version: 1,
    kind: "xlsx",
    sections: [
      {
        id: "sheet-1",
        type: "sheet",
        title: "Long Sheet",
        html: makePages("Alpha", 4).map((page) => page.html).join(""),
        pages: makePages("Alpha", 4),
        pageCount: 4
      },
      {
        id: "sheet-2",
        type: "sheet",
        title: "Second Sheet",
        html: makePages("Beta", 2).map((page) => page.html).join(""),
        pages: makePages("Beta", 2),
        pageCount: 2
      }
    ],
    summary: { sectionCount: 2, pageCount: 6, chartCount: 1 },
    warnings: [],
    truncated: false
  };
}

function createApi(layout) {
  return {
    async multiPost(route) {
      if (route === "/node/files/preview") {
        return {
          ok: true,
          kind: "xlsx",
          name: "long.xlsx",
          bytes: 4096,
          text: "Sheet text",
          truncated: false,
          layout
        };
      }
      return { ok: true };
    }
  };
}

test("Office paginated layout renders pager controls, jumps pages and resets on section change", async () => {
  const { files, root } = loadFiles(createApi(pagedLayout()));
  await files.openPreview({
    path: "/srv/long.xlsx",
    name: "long.xlsx",
    type: "file",
    size: 4096
  });
  assert.equal(files.state.preview.officePage, 0);
  assert.equal(files.state.preview.officeContinuous, false);
  assert.match(root.innerHTML, /data-office-pager/);
  assert.match(root.innerHTML, /第 1 \/ 4 页/);
  assert.match(root.innerHTML, /Alpha page 1 unique/);
  assert.doesNotMatch(root.innerHTML, /Alpha page 2 unique/);
  assert.match(root.innerHTML, /od-layout-chart/);

  root.clickAction("preview-office-page", { officePageDirection: "next" });
  assert.equal(files.state.preview.officePage, 1);
  assert.match(root.innerHTML, /第 2 \/ 4 页/);
  assert.match(root.innerHTML, /Alpha page 2 unique/);
  assert.doesNotMatch(root.innerHTML, /Alpha page 1 unique/);

  root.clickAction("preview-office-page", { officePageDirection: "next" });
  root.clickAction("preview-office-page", { officePageDirection: "next" });
  root.clickAction("preview-office-page", { officePageDirection: "next" });
  assert.equal(files.state.preview.officePage, 3);
  assert.match(root.innerHTML, /第 4 \/ 4 页/);
  assert.match(root.innerHTML, /Alpha page 4 unique/);

  root.clickAction("preview-office-page", { officePageDirection: "prev" });
  assert.equal(files.state.preview.officePage, 2);

  root.change({
    matches: (selector) => selector === "[data-office-page-select]",
    value: "0"
  });
  assert.equal(files.state.preview.officePage, 0);
  assert.match(root.innerHTML, /Alpha page 1 unique/);

  root.clickAction("preview-office-page", { officePageDirection: "next" });
  assert.equal(files.state.preview.officePage, 1);
  root.clickAction("preview-office-section", { index: "1" });
  assert.equal(files.state.preview.officeSection, 1);
  assert.equal(files.state.preview.officePage, 0);
  assert.match(root.innerHTML, /第 1 \/ 2 页/);
  assert.match(root.innerHTML, /Beta page 1 unique/);
  assert.doesNotMatch(root.innerHTML, /Beta page 2 unique/);

  root.clickAction("preview-office-page", { officePageDirection: "next" });
  assert.equal(files.state.preview.officePage, 1);
  assert.match(root.innerHTML, /Beta page 2 unique/);
  files.reset(null);
});

test("Office continuous view shows all pages and disables paged navigation", async () => {
  const { files, root } = loadFiles(createApi(pagedLayout()));
  await files.openPreview({
    path: "/srv/long.xlsx",
    name: "long.xlsx",
    type: "file",
    size: 4096
  });
  root.change({
    matches: (selector) => selector === "[data-office-continuous-toggle]",
    checked: true
  });
  assert.equal(files.state.preview.officeContinuous, true);
  assert.match(root.innerHTML, /tfiles-office-pages is-continuous/);
  assert.match(root.innerHTML, /Alpha page 1 unique/);
  assert.match(root.innerHTML, /Alpha page 4 unique/);
  assert.match(root.innerHTML, /全部 4 页/);
  assert.match(root.innerHTML, /data-office-page-direction="prev"[^>]*disabled/);
  assert.match(root.innerHTML, /data-office-page-direction="next"[^>]*disabled/);

  const prevented = root.keydown("PageDown");
  assert.equal(prevented, false);
  assert.equal(files.state.preview.officePage, 0);

  root.change({
    matches: (selector) => selector === "[data-office-continuous-toggle]",
    checked: false
  });
  assert.equal(files.state.preview.officeContinuous, false);
  assert.doesNotMatch(root.innerHTML, /tfiles-office-pages is-continuous/);
  assert.match(root.innerHTML, /Alpha page 1 unique/);
  assert.doesNotMatch(root.innerHTML, /Alpha page 2 unique/);
  files.reset(null);
});

test("Office page navigation responds to PageUp/PageDown and keeps old single-page layouts unchanged", async () => {
  const { files, root } = loadFiles(createApi(pagedLayout()));
  await files.openPreview({
    path: "/srv/long.xlsx",
    name: "long.xlsx",
    type: "file",
    size: 4096
  });
  assert.equal(root.keydown("PageDown"), true);
  assert.equal(files.state.preview.officePage, 1);
  assert.match(root.innerHTML, /Alpha page 2 unique/);
  assert.equal(root.keydown("PageUp"), true);
  assert.equal(files.state.preview.officePage, 0);
  assert.match(root.innerHTML, /Alpha page 1 unique/);
  files.reset(null);

  const legacyLayout = {
    ok: true,
    version: 1,
    kind: "xlsx",
    sections: [{
      id: "sheet-1",
      type: "sheet",
      title: "Legacy Sheet",
      html: '<div class="od-sheet-table-wrap"><table class="od-sheet-table"><tbody><tr><td>Legacy body</td></tr></tbody></table></div>'
    }],
    summary: { sectionCount: 1 },
    warnings: [],
    truncated: false
  };
  const legacy = loadFiles(createApi(legacyLayout));
  await legacy.files.openPreview({
    path: "/srv/legacy.xlsx",
    name: "legacy.xlsx",
    type: "file",
    size: 512
  });
  assert.match(legacy.root.innerHTML, /Legacy body/);
  assert.doesNotMatch(legacy.root.innerHTML, /data-office-pager/);
  assert.doesNotMatch(legacy.root.innerHTML, /tfiles-office-page/);
  assert.equal(legacy.root.keydown("PageDown"), false);
  legacy.files.reset(null);
});

test("Office pagination and chart UI styles and handlers are wired", () => {
  assert.match(rendererSource, /data-office-pager/);
  assert.match(rendererSource, /data-office-page-select/);
  assert.match(rendererSource, /data-office-continuous-toggle/);
  assert.match(rendererSource, /preview-office-page/);
  assert.match(rendererSource, /stepOfficePage/);
  assert.match(rendererSource, /PageDown/);
  assert.match(rendererCss, /\.tfiles-office-pager\s*\{/);
  assert.match(rendererCss, /\.tfiles-office-pages\.is-continuous\s*\{/);
  assert.match(rendererCss, /\.tfiles-office-section \.od-layout-chart\s*\{/);
  assert.match(rendererCss, /\.tfiles-office-section \.od-layout-chart-canvas svg\s*\{/);
});
