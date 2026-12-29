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
    keydown(key, target = {}) {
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

function workbookLayout() {
  return {
    ok: true,
    version: 1,
    kind: "xlsx",
    sections: [
      {
        id: "sheet-1",
        type: "sheet",
        title: 'Sales & <Q1>',
        html: '<div class="od-sheet-table-wrap"><table class="od-sheet-table"><tbody><tr><td class="od-sheet-cell is-number">12</td></tr></tbody></table></div>'
      },
      {
        id: "sheet-2",
        type: "sheet",
        title: "Summary",
        html: '<div class="od-sheet-table-wrap"><table class="od-sheet-table"><tbody><tr><td class="od-sheet-cell">&lt;script&gt;bad()&lt;/script&gt;</td></tr></tbody></table></div>'
      }
    ],
    summary: { sectionCount: 2 },
    warnings: ["Rows limited to preview cap"],
    truncated: true
  };
}

test("Office layout preview renders safe section tabs, switches views and reports truncation", async () => {
  const calls = [];
  const layout = workbookLayout();
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/preview") {
        return {
          ok: true,
          kind: "xlsx",
          name: "sales.xlsx",
          bytes: 4096,
          text: "Sheet: Sales\nA1: 12",
          truncated: false,
          layout
        };
      }
      return { ok: true };
    }
  };
  const { files, root } = loadFiles(api);
  await files.openPreview({
    path: "/srv/sales.xlsx",
    name: "sales.xlsx",
    type: "file",
    size: 4096
  });
  assert.equal(files.state.preview.officeView, "layout");
  assert.equal(files.state.preview.officeSection, 0);
  assert.match(root.innerHTML, /版式视图/);
  assert.match(root.innerHTML, /文本视图/);
  assert.match(root.innerHTML, /Sales &amp; &lt;Q1&gt;/);
  assert.doesNotMatch(root.innerHTML, /Sales & <Q1>/);
  assert.match(root.innerHTML, /Includes 2 sheets|2 个工作表/);
  assert.match(root.innerHTML, /od-sheet-table/);
  assert.match(root.innerHTML, /Rows limited to preview cap/);
  assert.match(root.innerHTML, /内容超过安全预览上限/);
  assert.match(rendererCss, /\.tfiles-office-preview/);
  assert.match(rendererCss, /\.tfiles-office-section/);
  assert.match(rendererCss, /\.od-sheet-table/);
  assert.match(rendererCss, /\.od-slide-content/);

  root.clickAction("preview-office-section", { index: "1" });
  assert.equal(files.state.preview.officeSection, 1);
  assert.match(root.innerHTML, /Summary/);
  assert.match(root.innerHTML, /class="is-active"[^>]*data-tf-action="preview-office-section"[^>]*data-index="1"|data-index="1"[^>]*class="is-active"/);

  root.clickAction("preview-office-view", { view: "text" });
  assert.equal(files.state.preview.officeView, "text");
  assert.match(root.innerHTML, /Excel 文本预览/);
  assert.match(root.innerHTML, /Sheet: Sales/);
  assert.match(root.innerHTML, /版式视图/);

  root.clickAction("preview-office-view", { view: "layout" });
  assert.equal(files.state.preview.officeView, "layout");
  assert.match(root.innerHTML, /od-sheet-table/);

  const sectionTab = {
    dataset: { officeSectionTab: "" },
    closest(selector) {
      return selector.includes("[data-office-view-tab]") ? sectionTab : null;
    }
  };
  assert.equal(root.keydown("ArrowRight", sectionTab), true);
  assert.equal(files.state.preview.officeSection, 0);
  assert.equal(root.keydown("End", sectionTab), true);
  assert.equal(files.state.preview.officeSection, 1);

  const viewTab = {
    dataset: { officeViewTab: "" },
    closest(selector) {
      return selector.includes("[data-office-view-tab]") ? viewTab : null;
    }
  };
  assert.equal(root.keydown("ArrowRight", viewTab), true);
  assert.equal(files.state.preview.officeView, "text");
  assert.equal(root.keydown("ArrowLeft", viewTab), true);
  assert.equal(files.state.preview.officeView, "layout");
  files.reset(null);
});

test("Office layout failure falls back to text and keeps an actionable reason", async () => {
  const api = {
    async multiPost(route) {
      if (route === "/node/files/preview") {
        return {
          ok: true,
          kind: "docx",
          name: "manual.docx",
          bytes: 512,
          text: "Fallback document text",
          layout: { ok: false, error: "damaged relationships" }
        };
      }
      return { ok: true };
    }
  };
  const { files, root } = loadFiles(api);
  await files.openPreview({
    path: "/srv/manual.docx",
    name: "manual.docx",
    type: "file",
    size: 512
  });
  assert.equal(files.state.preview.officeView, "text");
  assert.match(root.innerHTML, /Word 文本预览/);
  assert.match(root.innerHTML, /Fallback document text/);
  assert.match(root.innerHTML, /版式预览不可用：damaged relationships/);
  assert.doesNotMatch(root.innerHTML, /tfiles-office-toolbar/);
  files.reset(null);
});
