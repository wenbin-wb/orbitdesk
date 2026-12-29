const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const rendererRoot = path.join(__dirname, "..", "src", "renderer");
const rendererSource = fs.readFileSync(
  path.join(rendererRoot, "terminal-files.js"),
  "utf8"
);
const rendererCss = fs.readFileSync(
  path.join(rendererRoot, "terminal-files.css"),
  "utf8"
);
const indexHtml = fs.readFileSync(
  path.join(rendererRoot, "index.html"),
  "utf8"
);

function tick() {
  return new Promise((resolve) => setImmediate(resolve));
}

function pause(milliseconds = 12) {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

async function waitFor(predicate, attempts = 500) {
  for (let attempt = 0; attempt < attempts; attempt += 1) {
    if (predicate()) return;
    await pause(2);
  }
  throw new Error("condition was not met");
}

function deferred() {
  let settled = false;
  let resolvePromise;
  let rejectPromise;
  const promise = new Promise((resolve, reject) => {
    resolvePromise = resolve;
    rejectPromise = reject;
  });
  return {
    promise,
    get settled() {
      return settled;
    },
    resolve(value) {
      if (settled) return;
      settled = true;
      resolvePromise(value);
    },
    reject(error) {
      if (settled) return;
      settled = true;
      rejectPromise(error);
    }
  };
}

function namedError(name, message) {
  const error = new Error(message);
  error.name = name;
  return error;
}

function cancelledError() {
  return namedError("RenderingCancelledException", "Rendering cancelled");
}

function createCanvas() {
  return {
    width: 0,
    height: 0,
    style: {},
    getContext() {
      return {};
    }
  };
}

function createStage() {
  return {
    clientWidth: 344,
    clientHeight: 480,
    getBoundingClientRect() {
      return { width: this.clientWidth, height: this.clientHeight };
    }
  };
}

function createOverlay() {
  return {
    hidden: true,
    attributes: new Set(["hidden"]),
    setAttribute(name) {
      this.attributes.add(name);
      if (name === "hidden") this.hidden = true;
    },
    removeAttribute(name) {
      this.attributes.delete(name);
      if (name === "hidden") this.hidden = false;
    }
  };
}

function createDomRoot() {
  const listeners = new Map();
  return {
    _html: "",
    stage: null,
    canvas: null,
    overlay: null,
    annotationOverlay: null,
    searchHighlight: null,
    zoomLabel: null,
    get innerHTML() {
      return this._html;
    },
    set innerHTML(value) {
      this._html = String(value);
      this.stage = this._html.includes('data-tf-region="pdf-stage"')
        ? createStage()
        : null;
      this.canvas = this._html.includes('data-tf-region="pdf-canvas"')
        ? createCanvas()
        : null;
      this.overlay = this._html.includes('data-tf-region="pdf-rendering"')
        ? createOverlay()
        : null;
      const overlayMatch = this._html.match(
        /data-tf-region="pdf-overlay">([\s\S]*?)<\/div>\s*<div class="tfiles-pdf-search-highlight/
      );
      this.annotationOverlay = overlayMatch
        ? { innerHTML: overlayMatch[1], hidden: false }
        : null;
      const searchMatch = this._html.match(
        /data-tf-region="pdf-search-highlight"[^>]*>([\s\S]*?)<\/div>/
      );
      this.searchHighlight = searchMatch
        ? {
            innerHTML: searchMatch[1],
            hidden: searchMatch[0].includes(" hidden>")
          }
        : null;
      const zoomMatch = this._html.match(/data-tf-region="pdf-zoom-label"[^>]*>([^<]+)</);
      this.zoomLabel = zoomMatch ? { textContent: zoomMatch[1] } : null;
    },
    addEventListener(type, listener) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(listener);
    },
    removeEventListener(type, listener) {
      listeners.get(type)?.delete(listener);
    },
    querySelector(selector) {
      if (selector === '[data-tf-region="pdf-stage"]') return this.stage;
      if (selector === '[data-tf-region="pdf-canvas"]') return this.canvas;
      if (selector === '[data-tf-region="pdf-rendering"]') return this.overlay;
      if (selector === '[data-tf-region="pdf-overlay"]') return this.annotationOverlay;
      if (selector === '[data-tf-region="pdf-search-highlight"]') return this.searchHighlight;
      if (selector === '[data-tf-region="pdf-zoom-label"]') return this.zoomLabel;
      return null;
    },
    querySelectorAll() {
      return [];
    },
    contains() {
      return true;
    },
    dispatch(type, event) {
      for (const listener of listeners.get(type) || []) listener(event);
    },
    clickAction(action, dataset = {}) {
      const button = {
        dataset: {
          tfAction: action,
          ...dataset
        }
      };
      this.dispatch("click", {
        target: {
          closest(selector) {
            return selector === "[data-tf-action]" ? button : null;
          }
        },
        preventDefault() {},
        stopPropagation() {}
      });
    }
  };
}

function createResizeObserverClass(instances) {
  return class FakeResizeObserver {
    constructor(callback) {
      this.callback = callback;
      this.targets = [];
      this.disconnected = false;
      instances.push(this);
    }

    observe(target) {
      this.targets.push(target);
    }

    disconnect() {
      this.disconnected = true;
      this.targets = [];
    }

    trigger() {
      if (!this.disconnected) this.callback([], this);
    }
  };
}

function createPdfHarness(options = {}) {
  const state = {
    workers: [],
    pdfWorkers: [],
    loadingTasks: [],
    documents: [],
    pages: [],
    renderCalls: [],
    renderTasks: [],
    resizeObservers: [],
    resizeListeners: new Set()
  };
  const ResizeObserverClass = createResizeObserverClass(state.resizeObservers);

  class FakeWorker {
    constructor(url, workerOptions) {
      this.url = String(url);
      this.options = workerOptions;
      this.listeners = new Map();
      this.terminated = 0;
      state.workers.push(this);
    }

    addEventListener(type, listener) {
      if (!this.listeners.has(type)) this.listeners.set(type, new Set());
      this.listeners.get(type).add(listener);
    }

    removeEventListener(type, listener) {
      this.listeners.get(type)?.delete(listener);
    }

    terminate() {
      this.terminated += 1;
    }

    emit(type, event) {
      for (const listener of this.listeners.get(type) || []) listener(event);
    }
  }

  class FakePDFWorker {
    constructor(parameters) {
      this.parameters = parameters;
      this.destroyed = 0;
      state.pdfWorkers.push(this);
    }

    destroy() {
      this.destroyed += 1;
    }
  }

  function buildDocument(loadingTask, documentOptions = {}) {
    const pageCount = Number(documentOptions.pageCount ?? options.pageCount ?? 3);
    const pageSizes = documentOptions.pageSizes || options.pageSizes || null;
    const documentProxy = {
      numPages: pageCount,
      destroyed: 0,
      getPageRequests: [],
      async getPage(index) {
        this.getPageRequests.push(index);
        if (options.getPageError) throw options.getPageError;
        if (index < 1 || index > pages.length) {
          throw namedError("InvalidPDFException", "Invalid page index");
        }
        return pages[index - 1];
      },
      destroy() {
        this.destroyed += 1;
        loadingTask.destroyed += 1;
        if (options.destroyPromise) return options.destroyPromise;
        return undefined;
      }
    };
    const pages = Array.from({ length: pageCount }, (_, index) => {
      const size = pageSizes?.[index] || { width: 612, height: 792 };
      const pageText = typeof options.pageText === "function"
        ? options.pageText(index + 1, size)
        : options.pageTexts?.[index] ?? options.pageText;
      const page = {
        index,
        cleanupCount: 0,
        getViewport({ scale }) {
          return {
            width: size.width * scale,
            height: size.height * scale
          };
        },
        render(parameters) {
          const renderDeferred = deferred();
          const renderTask = {
            pageIndex: index,
            parameters,
            cancelled: 0,
            resolve: renderDeferred.resolve,
            reject: renderDeferred.reject,
            promise: renderDeferred.promise,
            cancel() {
              this.cancelled += 1;
              renderDeferred.reject(cancelledError());
            }
          };
          state.renderTasks.push(renderTask);
          state.renderCalls.push(renderTask);
          const configuredError = typeof options.renderError === "function"
            ? options.renderError(index, parameters)
            : options.renderError;
          if (configuredError) {
            renderDeferred.reject(configuredError);
          } else if (options.manualRender !== true) {
            renderDeferred.resolve();
          }
          return renderTask;
        },
        cleanup() {
          this.cleanupCount += 1;
        },
        getTextContent() {
          if (options.textContentError) return Promise.reject(options.textContentError);
          if (typeof options.getTextContent === "function") {
            return options.getTextContent(index + 1, size);
          }
          if (pageText !== undefined) {
            return Promise.resolve({
              items: [{ str: String(pageText) }]
            });
          }
          return Promise.resolve({
            items: [{ str: `Searchable page ${index + 1}` }]
          });
        }
      };
      state.pages.push(page);
      return page;
    });
    documentProxy.pages = pages;
    state.documents.push(documentProxy);
    return documentProxy;
  }

  const library = {
    version: "3.11.174",
    GlobalWorkerOptions: { workerSrc: "" },
    VerbosityLevel: { ERRORS: 0 },
    PDFWorker: FakePDFWorker,
    getDocument(parameters) {
      const loadingDeferred = deferred();
      const loadingTask = {
        parameters,
        promise: loadingDeferred.promise,
        destroyed: 0,
        document: null,
        resolve(documentOptions) {
          if (loadingDeferred.settled) return;
          this.document = buildDocument(this, documentOptions);
          loadingDeferred.resolve(this.document);
        },
        reject(error) {
          loadingDeferred.reject(error);
        },
        destroy() {
          this.destroyed += 1;
          if (!loadingDeferred.settled) {
            loadingDeferred.reject(namedError("AbortException", "Loading aborted"));
          }
        }
      };
      state.loadingTasks.push(loadingTask);
      const loadError = typeof options.loadingError === "function"
        ? options.loadingError(parameters)
        : options.loadingError;
      if (loadError) {
        loadingTask.reject(loadError);
      } else if (options.autoReady !== false) {
        loadingTask.resolve();
      }
      return loadingTask;
    }
  };

  return {
    library,
    WorkerClass: FakeWorker,
    ResizeObserverClass,
    state
  };
}

function createMemoryStorage(seed = {}) {
  const values = new Map(Object.entries(seed));
  return {
    get length() {
      return values.size;
    },
    getItem(key) {
      return values.has(String(key)) ? values.get(String(key)) : null;
    },
    setItem(key, value) {
      values.set(String(key), String(value));
    },
    removeItem(key) {
      values.delete(String(key));
    },
    dump() {
      return Object.fromEntries(values);
    }
  };
}

function loadPdfModule(api, harness = createPdfHarness(), options = {}) {
  const root = createDomRoot();
  const context = {
    window: {
      OrbitApi: api,
      pdfjsLib: harness.library,
      localStorage: options.localStorage,
      Worker: harness.WorkerClass,
      URL,
      location: { href: "orbitdesk://renderer/index.html" },
      devicePixelRatio: 2,
      ResizeObserver: harness.ResizeObserverClass,
      requestAnimationFrame(callback) {
        return setTimeout(() => callback(Date.now()), 0);
      },
      cancelAnimationFrame(handle) {
        clearTimeout(handle);
      },
      addEventListener(type, listener) {
        if (type === "resize") harness.state.resizeListeners.add(listener);
      },
      removeEventListener(type, listener) {
        if (type === "resize") harness.state.resizeListeners.delete(listener);
      }
    },
    document: {
      documentElement: { lang: "zh-CN" },
      baseURI: "orbitdesk://renderer/index.html",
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
    Intl,
    URL
  };
  vm.createContext(context);
  vm.runInContext(rendererSource, context, { filename: "terminal-files.js" });
  const files = context.window.OrbitTerminalFiles;
  files.mount(root, { api, toast: options.toast });
  files.reset({ id: "machine-a", name: "A" });
  return { files, root, context };
}

function base64Pdf(content = "%PDF-1.7\n1 0 obj\n<<>>\nendobj\n%%EOF\n") {
  return Buffer.from(content, "utf8").toString("base64");
}

function createPreviewApi(options = {}) {
  const calls = [];
  const readRequests = [];
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: payload.path || "/", entries: [] };
      }
      if (route === "/node/files/pdfText" ||
          route === "/node/files/preview") {
        if (typeof options.preview === "function") return options.preview(payload);
        if (options.previewError) throw options.previewError;
        return {
          ok: true,
          kind: "pdf",
          text: options.text ?? "Hello PDF\nSecond page",
          pageCount: options.pageCount ?? 3,
          bytes: 64,
          name: "manual.pdf"
        };
      }
      if (route === "/node/files/read") {
        if (typeof options.read === "function") return options.read(payload, readRequests);
        if (options.readError) throw options.readError;
        return {
          ok: true,
          binary: true,
          encoding: "base64",
          content: base64Pdf(options.pdfContent),
          bytes: Buffer.from(options.pdfContent || "%PDF-1.7\n%%EOF\n").length
        };
      }
      return { ok: true };
    }
  };
  return { api, calls, readRequests };
}

function getPageInputValue(html) {
  return html.match(/data-tf-input="pdf-page"[^>]*value="(\d+)"/)?.[1] || "";
}

function annotationStyleAt(html, annotationId) {
  const match = html.match(
    new RegExp(`data-pdf-mark="${annotationId}"[^>]*style="([^"]+)"`)
  );
  return match ? match[1] : "";
}

function cssOffset(style, property) {
  const match = style.match(new RegExp(`${property}:(\\d+(?:\\.\\d+)?)px`));
  return match ? Number(match[1]) : null;
}

test("PDF helpers compute fit/zoom DPI plans, page bounds and error classes", () => {
  const { files } = loadPdfModule(createPreviewApi().api);
  const actual = files.pdfRenderPlan({
    pageWidth: 612,
    pageHeight: 792,
    zoom: 1,
    fitWidth: false,
    devicePixelRatio: 2
  });
  assert.equal(Math.round(actual.cssWidth), 816);
  assert.equal(Math.round(actual.cssHeight), 1056);
  assert.equal(actual.zoom, 1);
  assert.equal(actual.outputScale, 2);
  assert.equal(actual.pixelWidth, 1632);
  assert.equal(actual.pixelHeight, 2112);

  const fit = files.pdfRenderPlan({
    pageWidth: 612,
    pageHeight: 792,
    availableWidth: 320,
    fitWidth: true,
    devicePixelRatio: 2
  });
  assert.equal(fit.cssWidth, 320);
  assert.equal(fit.pixelWidth, 640);
  assert.ok(Math.abs(fit.zoom - (320 / 612) / (96 / 72)) < 1e-9);

  const cappedDpr = files.pdfRenderPlan({
    pageWidth: 100,
    pageHeight: 100,
    zoom: 1,
    fitWidth: false,
    devicePixelRatio: 8
  });
  assert.equal(cappedDpr.pixelRatio, 3);
  assert.equal(cappedDpr.outputScale, 3);
  const cappedCanvas = files.pdfRenderPlan({
    pageWidth: 14400,
    pageHeight: 14400,
    zoom: 1,
    fitWidth: false,
    devicePixelRatio: 2
  });
  assert.ok(cappedCanvas.pixelWidth <= 16384);
  assert.ok(cappedCanvas.pixelHeight <= 16384);
  assert.ok(cappedCanvas.pixelWidth * cappedCanvas.pixelHeight <= 16 * 1024 * 1024);

  assert.equal(files.nextPdfZoom(0.5, "in"), 0.75);
  assert.equal(files.nextPdfZoom(1.1, "out"), 1);
  assert.equal(files.nextPdfZoom(4, "in"), 4);
  assert.equal(files.normalizePdfPageNumber(0, 5), 1);
  assert.equal(files.normalizePdfPageNumber(99, 5), 5);
  assert.equal(files.normalizePdfPageNumber("bad", 5), 1);
  assert.equal(files.pdfErrorKind(namedError("PasswordException", "Password required")), "encrypted");
  assert.equal(files.pdfErrorKind(namedError("InvalidPDFException", "Invalid PDF")), "damaged");
  assert.equal(files.pdfErrorKind(cancelledError()), "cancelled");
  assert.equal(files.pdfErrorKind(new Error("network failed")), "error");

  const decoded = files.decodePdfReadBytes({
    ok: true,
    binary: true,
    encoding: "base64",
    content: Buffer.from("%PDF-1.7 test", "utf8").toString("base64")
  });
  assert.equal(Buffer.from(decoded).toString("utf8"), "%PDF-1.7 test");
  const encoded = files.decodePdfReadBytes({
    ok: true,
    binary: false,
    encoding: "utf8",
    content: "%PDF-1.7 ascii"
  });
  assert.equal(Buffer.from(encoded).toString("utf8"), "%PDF-1.7 ascii");
  assert.throws(
    () => files.decodePdfReadBytes({ ok: true, content: "", encoding: "utf8" }),
    (error) => error.code === "PDF_EMPTY"
  );
  assert.throws(
    () => files.decodePdfReadBytes({
      ok: true,
      bytes: 2 * 1024 * 1024 + 1,
      content: "x"
    }),
    (error) => error.code === "PDF_TOO_LARGE"
  );
});

test("PDF preview renders high-DPI canvases and supports navigation, zoom and view switching", async () => {
  const harness = createPdfHarness({ pageCount: 3 });
  const { api, calls } = createPreviewApi({ pageCount: 3 });
  const { files, root } = loadPdfModule(api, harness);

  await files.openPreview({
    path: "/srv/manual.pdf",
    name: "manual.pdf",
    type: "file",
    size: 64
  });
  assert.deepEqual(calls.slice(0, 2).map((call) => call.route), [
    "/node/files/read",
    "/node/files/pdfText"
  ]);
  assert.equal(calls[0].payload.forceBase64, true);
  assert.equal(calls[1].payload.path, "/srv/manual.pdf");
  assert.equal(typeof calls[1].payload.contentBase64, "string");
  await waitFor(() => files.state.pdfPreview.phase === "ready" && harness.state.renderCalls.length >= 1);

  assert.equal(files.state.pdfPreview.pageCount, 3);
  assert.equal(files.state.pdfPreview.pageNumber, 1);
  assert.equal(files.state.pdfPreview.fitWidth, true);
  assert.equal(harness.state.documents.length, 1);
  assert.equal(harness.state.workers.length, 1);
  assert.match(
    harness.state.workers[0].url,
    /^orbitdesk:\/\/renderer\/vendor\/pdfjs\/build\/pdf\.worker\.min\.js$/
  );
  assert.equal(harness.library.GlobalWorkerOptions.workerSrc, harness.state.workers[0].url);
  const getDocumentParameters = harness.state.loadingTasks[0].parameters;
  assert.equal(getDocumentParameters.isEvalSupported, false);
  assert.equal(getDocumentParameters.enableXfa, false);
  assert.equal(getDocumentParameters.useWorkerFetch, false);
  assert.equal(getDocumentParameters.cMapPacked, true);
  assert.equal(getDocumentParameters.maxImageSize, 16 * 1024 * 1024);
  assert.equal(getDocumentParameters.canvasMaxAreaInBytes, 64 * 1024 * 1024);
  assert.match(getDocumentParameters.cMapUrl, /vendor\/pdfjs\/cmaps\/$/);
  assert.match(getDocumentParameters.standardFontDataUrl, /vendor\/pdfjs\/standard_fonts\/$/);
  assert.equal(getDocumentParameters.worker, harness.state.pdfWorkers[0]);
  assert.equal(
    Object.prototype.toString.call(getDocumentParameters.data),
    "[object Uint8Array]"
  );
  assert.ok(getDocumentParameters.data.length > 10);

  assert.equal(root.canvas.width, 640);
  assert.equal(root.canvas.height, 828);
  assert.equal(root.canvas.style.width, "320.00px");
  assert.equal(harness.state.renderCalls[0].pageIndex, 0);
  assert.deepEqual(Array.from(harness.state.documents[0].getPageRequests), [1]);
  assert.deepEqual(
    Array.from(harness.state.renderCalls[0].parameters.transform),
    [2, 0, 0, 2, 0, 0]
  );
  assert.equal(files.state.pdfPreview.zoom.toFixed(4), "0.3922");
  assert.match(root.innerHTML, /data-pdf-view="pages"/);
  assert.match(root.innerHTML, /PDF 文本预览 · 3 页/);
  assert.match(root.innerHTML, /Hello PDF/);

  files.setPdfZoom(1);
  await waitFor(() => harness.state.renderCalls.length >= 2);
  assert.equal(files.state.pdfPreview.fitWidth, false);
  assert.equal(files.state.pdfPreview.zoom, 1);
  assert.equal(root.canvas.width, 1632);
  assert.equal(root.canvas.style.width, "816.00px");
  assert.equal(root.zoomLabel.textContent, "100%");

  root.clickAction("preview-pdf-zoom-in");
  await waitFor(() => files.state.pdfPreview.zoom === 1.25);
  root.clickAction("preview-pdf-zoom-out");
  await waitFor(() => files.state.pdfPreview.zoom === 1);
  root.clickAction("preview-pdf-fit");
  await waitFor(() => files.state.pdfPreview.fitWidth && root.canvas.width === 640);

  root.clickAction("preview-pdf-next");
  await waitFor(() => files.state.pdfPreview.pageNumber === 2 &&
    harness.state.renderCalls.at(-1)?.pageIndex === 1);
  assert.equal(getPageInputValue(root.innerHTML), "2");

  let prevented = false;
  root.dispatch("submit", {
    target: {
      closest(selector) {
        return selector === "[data-tf-form]"
          ? {
              dataset: { tfForm: "pdf-page" },
              elements: { page: { value: "99" } }
            }
          : null;
      }
    },
    preventDefault() {
      prevented = true;
    }
  });
  await waitFor(() => files.state.pdfPreview.pageNumber === 3 &&
    harness.state.renderCalls.at(-1)?.pageIndex === 2);
  assert.equal(prevented, true);

  root.clickAction("preview-pdf-view", { view: "text" });
  assert.equal(files.state.pdfPreview.view, "text");
  assert.match(root.innerHTML, /data-pdf-view="text"/);
  assert.match(root.innerHTML, /id="tfiles-pdf-text"[^>]*>/);
  assert.doesNotMatch(root.innerHTML, /id="tfiles-pdf-text"[^>]*hidden/);
  assert.match(root.innerHTML, /id="tfiles-pdf-pages"[^>]*hidden/);
  assert.equal(files.state.pdfPreview.document, harness.state.documents[0]);
  assert.equal(harness.state.workers[0].terminated, 0);

  root.clickAction("preview-pdf-view", { view: "pages" });
  assert.equal(files.state.pdfPreview.view, "pages");
  await waitFor(() => root.stage && root.canvas?.width === 640);
  assert.equal(harness.state.documents[0].destroyed, 0);

  files.closePreview();
  assert.equal(harness.state.documents[0].destroyed, 1);
  assert.equal(harness.state.pdfWorkers[0].destroyed, 1);
  assert.equal(harness.state.workers[0].terminated, 1);
  assert.equal(harness.state.resizeObservers.at(-1).disconnected, true);
  assert.equal(harness.state.resizeListeners.size, 0);
});

test("PDF raw byte reads are lazy per preview and stale responses are isolated across files and nodes", async () => {
  const pendingReads = new Map();
  const calls = [];
  const harness = createPdfHarness({ pageCount: 1 });
  const api = {
    async multiPost(route, payload) {
      calls.push({ route, payload });
      if (route === "/node/files/list") {
        return { ok: true, path: "/", entries: [] };
      }
      if (route === "/node/files/pdfText" ||
          route === "/node/files/preview") {
        return {
          ok: true,
          kind: "pdf",
          text: `Text ${payload.path}`,
          pageCount: 1,
          bytes: 20
        };
      }
      if (route === "/node/files/read") {
        const pending = deferred();
        pendingReads.set(payload.path, pending);
        return pending.promise;
      }
      return { ok: true };
    }
  };
  const { files } = loadPdfModule(api, harness);

  void files.openPreview({ path: "/srv/first.pdf", name: "first.pdf", type: "file", size: 20 });
  await waitFor(() => pendingReads.has("/srv/first.pdf"));
  assert.equal(calls.filter((call) => call.route === "/node/files/read").length, 1);
  assert.equal(calls.some((call) => call.route === "/node/files/read" && call.payload.path === "/srv/other.pdf"), false);

  void files.openPreview({ path: "/srv/second.pdf", name: "second.pdf", type: "file", size: 20 });
  await waitFor(() => pendingReads.has("/srv/second.pdf"));
  pendingReads.get("/srv/second.pdf").resolve({
    ok: true,
    binary: true,
    encoding: "base64",
    content: base64Pdf("%PDF-1.7 second"),
    bytes: 14
  });
  await waitFor(() => files.state.pdfPreview.phase === "ready");
  assert.equal(harness.state.loadingTasks.length, 1);
  assert.equal(
    harness.state.loadingTasks[0].parameters.data.length,
    Buffer.byteLength("%PDF-1.7 second")
  );
  assert.equal(files.state.preview.path, "/srv/second.pdf");

  pendingReads.get("/srv/first.pdf").resolve({
    ok: true,
    binary: true,
    encoding: "base64",
    content: base64Pdf("%PDF-1.7 first"),
    bytes: 13
  });
  await pause(10);
  assert.equal(harness.state.loadingTasks.length, 1);
  assert.equal(files.state.preview.path, "/srv/second.pdf");

  void files.openPreview({ path: "/srv/third.pdf", name: "third.pdf", type: "file", size: 20 });
  await waitFor(() => pendingReads.has("/srv/third.pdf"));
  files.reset({ id: "machine-b", name: "B" });
  pendingReads.get("/srv/third.pdf").resolve({
    ok: true,
    binary: true,
    encoding: "base64",
    content: base64Pdf("%PDF-1.7 third"),
    bytes: 13
  });
  await pause(10);
  assert.equal(harness.state.loadingTasks.length, 1);
  assert.equal(files.state.preview, null);
  assert.equal(files.state.machineId, "machine-b");
});

test("PDF reloads on container resize and cancels rendering while releasing document and worker", async () => {
  const harness = createPdfHarness({ pageCount: 1, manualRender: true });
  const { api } = createPreviewApi({ pageCount: 1 });
  const { files, root } = loadPdfModule(api, harness);

  await files.openPreview({ path: "/srv/manual.pdf", name: "manual.pdf", type: "file", size: 64 });
  await waitFor(() => harness.state.renderCalls.length === 1);
  const firstRender = harness.state.renderCalls[0];
  firstRender.resolve();
  await waitFor(() => !files.state.pdfPreview.rendering);
  assert.equal(root.canvas.width, 640);

  root.stage.clientWidth = 524;
  root.stage.clientHeight = 600;
  harness.state.resizeObservers.at(-1).trigger();
  await waitFor(() => harness.state.renderCalls.length === 2);
  assert.equal(root.canvas.width, 1000);
  assert.equal(root.canvas.style.width, "500.00px");
  const secondRender = harness.state.renderCalls[1];
  assert.equal(secondRender.pageIndex, 0);

  files.closePreview();
  assert.equal(secondRender.cancelled, 1);
  assert.equal(harness.state.documents[0].destroyed, 1);
  assert.equal(harness.state.pdfWorkers[0].destroyed, 1);
  assert.equal(harness.state.workers[0].terminated, 1);
  await waitFor(() => harness.state.pages[0].cleanupCount >= 2);

  const pendingHarness = createPdfHarness({ autoReady: false });
  const pending = createPreviewApi();
  const pendingModule = loadPdfModule(pending.api, pendingHarness);
  await pendingModule.files.openPreview({
    path: "/srv/pending.pdf",
    name: "pending.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => pendingHarness.state.loadingTasks.length === 1);
  pendingModule.files.closePreview();
  assert.equal(pendingHarness.state.loadingTasks[0].destroyed, 1);
  assert.equal(pendingHarness.state.pdfWorkers[0].destroyed, 1);
  assert.equal(pendingHarness.state.workers[0].terminated, 1);
  pendingHarness.state.loadingTasks[0].resolve();
  await tick();
  assert.equal(pendingHarness.state.documents.length, 0);
});

test("PDF cleanup waits for asynchronous document destruction before terminating worker", async () => {
  const destroyDeferred = deferred();
  const harness = createPdfHarness({
    pageCount: 1,
    destroyPromise: destroyDeferred.promise
  });
  const { files } = loadPdfModule(createPreviewApi().api, harness);
  await files.openPreview({
    path: "/srv/async-destroy.pdf",
    name: "async-destroy.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => files.state.pdfPreview.phase === "ready");
  files.closePreview();
  assert.equal(harness.state.documents[0].destroyed, 1);
  assert.equal(harness.state.pdfWorkers[0].destroyed, 0);
  assert.equal(harness.state.workers[0].terminated, 0);
  destroyDeferred.resolve();
  await pause(10);
  assert.equal(harness.state.pdfWorkers[0].destroyed, 1);
  assert.equal(harness.state.workers[0].terminated, 1);
});

test("PDF failures fall back to extracted text with specific encrypted, damaged and render messages", async () => {
  const rawFailure = createPreviewApi({
    read: async () => ({ ok: false, error: "permission denied" })
  });
  const rawModule = loadPdfModule(rawFailure.api, createPdfHarness());
  await rawModule.files.openPreview({
    path: "/srv/raw.pdf",
    name: "raw.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => rawModule.files.state.pdfPreview.phase === "error");
  assert.equal(rawModule.files.state.pdfPreview.view, "text");
  assert.match(rawModule.root.innerHTML, /PDF 页面渲染失败/);
  assert.match(rawModule.root.innerHTML, /已显示文本视图/);
  assert.match(rawModule.root.innerHTML, /permission denied/);
  assert.match(rawModule.root.innerHTML, /Hello PDF/);
  assert.match(rawModule.root.innerHTML, /data-tf-action="preview-download"/);
  assert.match(rawModule.root.innerHTML, /data-tf-action="preview-retry"/);

  const encrypted = createPreviewApi();
  const encryptedModule = loadPdfModule(
    encrypted.api,
    createPdfHarness({ loadingError: namedError("PasswordException", "No password given") })
  );
  await encryptedModule.files.openPreview({
    path: "/srv/locked.pdf",
    name: "locked.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => encryptedModule.files.state.pdfPreview.phase === "encrypted");
  assert.equal(encryptedModule.files.state.pdfPreview.view, "text");
  assert.match(encryptedModule.root.innerHTML, /PDF 已加密/);
  assert.match(encryptedModule.root.innerHTML, /密码保护/);
  assert.match(encryptedModule.root.innerHTML, /Hello PDF/);
  assert.equal(encryptedModule.files.state.pdfPreview.document, null);
  assert.equal(encryptedModule.files.state.pdfPreview.worker, null);

  const damaged = createPreviewApi();
  const damagedModule = loadPdfModule(
    damaged.api,
    createPdfHarness({ loadingError: namedError("InvalidPDFException", "Invalid PDF structure") })
  );
  await damagedModule.files.openPreview({
    path: "/srv/broken.pdf",
    name: "broken.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => damagedModule.files.state.pdfPreview.phase === "damaged");
  assert.match(damagedModule.root.innerHTML, /PDF 文件已损坏/);
  assert.match(damagedModule.root.innerHTML, /已显示文本视图/);

  const renderHarness = createPdfHarness({
    pageCount: 1,
    renderError: new Error("canvas backend exploded")
  });
  const renderModule = loadPdfModule(createPreviewApi({ pageCount: 1 }).api, renderHarness);
  await renderModule.files.openPreview({
    path: "/srv/render.pdf",
    name: "render.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => renderModule.files.state.pdfPreview.phase === "error");
  assert.equal(renderModule.files.state.pdfPreview.view, "text");
  assert.match(renderModule.root.innerHTML, /canvas backend exploded/);
  assert.match(renderModule.root.innerHTML, /Hello PDF/);
  assert.equal(renderHarness.state.documents[0].destroyed, 1);
  assert.equal(renderHarness.state.workers[0].terminated, 1);
});

test("PDF page rendering can succeed when text extraction fails while preserving the text error", async () => {
  const harness = createPdfHarness({ pageCount: 2 });
  const api = createPreviewApi({
    preview: async () => ({ ok: false, error: "text extractor rejected layout" }),
    pageCount: 2
  });
  const { files, root } = loadPdfModule(api.api, harness);
  await files.openPreview({
    path: "/srv/scanned.pdf",
    name: "scanned.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => files.state.pdfPreview.phase === "ready" && harness.state.renderCalls.length === 1);
  assert.equal(files.state.preview.textError, "text extractor rejected layout");
  assert.match(root.innerHTML, /页面视图/);
  assert.match(root.innerHTML, /data-pdf-view="pages"/);

  files.setPdfPreviewView("text");
  assert.match(root.innerHTML, /文本提取不可用，页面视图仍可渲染/);
  assert.match(root.innerHTML, /text extractor rejected layout/);
  assert.match(root.innerHTML, /PDF 文本预览 · 2 页/);
});

test("PDF page rendering starts before slow text extraction finishes", async () => {
  const extraction = deferred();
  const harness = createPdfHarness({ pageCount: 2 });
  const api = createPreviewApi({
    preview: () => extraction.promise,
    pageCount: 2
  });
  const { files, root } = loadPdfModule(api.api, harness);
  const opening = files.openPreview({
    path: "/srv/slow-text.pdf",
    name: "slow-text.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() =>
    files.state.pdfPreview.phase === "ready" &&
    harness.state.renderCalls.length >= 1
  );
  assert.equal(files.state.preview.textLoading, true);
  assert.match(root.innerHTML, /data-pdf-view="pages"/);
  assert.match(root.innerHTML, /data-tf-region="pdf-canvas"/);

  extraction.resolve({
    ok: true,
    kind: "pdf",
    text: "Slow text loaded later",
    pageCount: 2,
    bytes: 64
  });
  await opening;
  assert.equal(files.state.preview.textLoading, false);
  assert.equal(files.state.preview.text, "Slow text loaded later");
  files.setPdfPreviewView("text");
  assert.match(root.innerHTML, /Slow text loaded later/);
});

test("PDF annotation helpers normalize, isolate, cap and migrate local stores", () => {
  const storage = createMemoryStorage();
  const { files, context } = loadPdfModule(createPreviewApi().api, createPdfHarness(), {
    localStorage: storage
  });
  const helpers = context.window.OrbitTerminalFiles;
  const normalized = helpers.normalizePdfStore({
    annotations: [
      {
        id: "a1",
        type: "highlight",
        page: 99,
        rect: [-0.2, 0.9, 0.3, 1.4],
        selectedText: "  quoted\n text  ",
        updatedAt: "bad"
      },
      { id: "a1", type: "note", page: 1 },
      { id: "a2", kind: "note", page: 2, comment: "note" }
    ],
    bookmarks: [
      { id: "b1", page: 8, createdAt: 10 },
      { id: "b1", page: 9 },
      { id: "b2", pageNumber: 2 }
    ]
  }, 4);
  assert.equal(normalized.annotations.length, 2);
  assert.equal(normalized.annotations[0].pageNumber, 4);
  assert.equal(normalized.annotations[0].rect.x, 0);
  assert.ok(normalized.annotations[0].rect.x + normalized.annotations[0].rect.width <= 1);
  assert.ok(normalized.annotations[0].rect.y + normalized.annotations[0].rect.height <= 1);
  assert.equal(normalized.annotations[0].quote, "quoted text");
  assert.equal(normalized.annotations[1].type, "note");
  assert.equal(normalized.bookmarks.length, 2);
  assert.equal(normalized.bookmarks[0].pageNumber, 4);
  assert.equal(normalized.bookmarks[1].pageNumber, 2);

  const bulk = Array.from({ length: 600 }, (_, index) => ({
    id: `bulk-${index}`,
    pageNumber: (index % 3) + 1,
    rect: [0.1, 0.1, 0.2, 0.2]
  }));
  assert.equal(helpers.normalizePdfStore({ annotations: bulk }, 3).annotations.length, 500);

  const firstKeys = helpers.pdfAnnotationStorageKeys("machine-a", "/srv/a.pdf", "hash-a");
  const secondMachine = helpers.pdfAnnotationStorageKeys("machine-b", "/srv/a.pdf", "hash-a");
  const secondFile = helpers.pdfAnnotationStorageKeys("machine-a", "/srv/b.pdf", "hash-b");
  assert.notEqual(firstKeys.current, secondMachine.current);
  assert.notEqual(firstKeys.current, secondFile.current);

  storage.setItem(firstKeys.legacy, JSON.stringify({
    version: 2,
    annotations: [
      { id: "legacy-a", pageNumber: 7, rect: [0.1, 0.2, 0.3, 0.1], note: "old page" }
    ],
    bookmarks: [{ id: "legacy-b", pageNumber: 6 }],
    pageCount: 10
  }));
  const loaded = helpers.loadPdfAnnotationStore("machine-a", "/srv/a.pdf", "hash-a", 0);
  assert.equal(loaded.migrated, true);
  assert.equal(loaded.annotations[0].pageNumber, 7);
  assert.equal(loaded.bookmarks[0].pageNumber, 6);
  assert.ok(storage.getItem(firstKeys.current));
  assert.equal(storage.getItem(firstKeys.legacy), null);
  assert.equal(helpers.loadPdfAnnotationStore("machine-b", "/srv/a.pdf", "hash-a", 0).annotations.length, 0);
});

test("PDF text search debounces, navigates matches, jumps pages and ignores stale work", async () => {
  const slowSearch = deferred();
  const harness = createPdfHarness({
    pageCount: 3,
    pageTexts: [
      "Alpha document opening",
      "beta alpha detail",
      "final ALPHA page"
    ]
  });
  const { files, root } = loadPdfModule(createPreviewApi().api, harness);
  await files.openPreview({
    path: "/srv/search.pdf",
    name: "search.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => files.state.pdfPreview.phase === "ready");

  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="pdf-search"]',
      value: "alpha"
    }
  });
  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="pdf-search"]',
      value: "beta alpha"
    }
  });
  await waitFor(() =>
    files.state.pdfPreview.searchQuery === "beta alpha" &&
    files.state.pdfPreview.searchScanned &&
    !files.state.pdfPreview.searchLoading
  );
  assert.equal(files.state.pdfPreview.searchQuery, "beta alpha");
  assert.equal(files.state.pdfPreview.searchMatches.length, 1);
  assert.equal(files.state.pdfPreview.pageNumber, 2);
  assert.match(root.innerHTML, /1 \/ 1/);

  files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="pdf-search"]',
      value: "missing"
    }
  });
  await waitFor(() =>
    files.state.pdfPreview.searchQuery === "missing" &&
    files.state.pdfPreview.searchScanned &&
    !files.state.pdfPreview.searchLoading
  );
  assert.equal(files.state.pdfPreview.searchMatches.length, 0);
  assert.match(root.innerHTML, /没有匹配的文本/);

  const raceSearch = deferred();
  const raceHarness = createPdfHarness({
    pageCount: 2,
    getTextContent(pageNumber) {
      return pageNumber === 1
        ? raceSearch.promise
        : Promise.resolve({ items: [{ str: "fresh needle" }] });
    }
  });
  const race = loadPdfModule(createPreviewApi({ pageCount: 2 }).api, raceHarness);
  await race.files.openPreview({
    path: "/srv/race.pdf",
    name: "race.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => race.files.state.pdfPreview.phase === "ready");
  race.files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="pdf-search"]',
      value: "old"
    }
  });
  await waitFor(() => race.files.state.pdfPreview.searchLoading);
  race.files.handleInput({
    target: {
      matches: (selector) => selector === '[data-tf-input="pdf-search"]',
      value: "fresh"
    }
  });
  await waitFor(() =>
    race.files.state.pdfPreview.searchQuery === "fresh" &&
    race.files.state.pdfPreview.textZone?.loading
  );
  raceSearch.resolve({ items: [{ str: "old result" }] });
  await waitFor(() => !race.files.state.pdfPreview.searchLoading &&
    race.files.state.pdfPreview.searchScanned);
  assert.equal(race.files.state.pdfPreview.searchQuery, "fresh");
  assert.equal(race.files.state.pdfPreview.searchScanned, true);
});

test("PDF bookmarks, annotations, note edits and coordinate overlays survive zoom redraws", async () => {
  const storage = createMemoryStorage();
  const harness = createPdfHarness({
    pageCount: 2,
    pageTexts: ["first page", "second page"]
  });
  const { files, root, context } = loadPdfModule(
    createPreviewApi({ pageCount: 2 }).api,
    harness,
    { localStorage: storage }
  );
  await files.openPreview({
    path: "/srv/notes.pdf",
    name: "notes.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => files.state.pdfPreview.phase === "ready");
  const session = files.state.pdfPreview;

  root.clickAction("preview-pdf-toggle-bookmark", { page: "1" });
  assert.equal(session.bookmarks.length, 1);
  files.setPdfPage(2);
  root.clickAction("preview-pdf-toggle-bookmark", { page: "2" });
  await waitFor(() => session.pageNumber === 2);
  root.clickAction("preview-pdf-bookmark-jump", {
    bookmarkId: session.bookmarks[0].id
  });
  assert.equal(session.pageNumber, 1);
  await waitFor(() => session.pagePlan && harness.state.renderCalls.at(-1)?.pageIndex === 0);

  const first = context.window.OrbitTerminalFiles.addPdfAnnotation({
    type: "highlight",
    pageNumber: 1,
    rect: [0.12, 0.25, 0.5, 0.35],
    quote: "selected text",
    note: "initial note"
  });
  assert.ok(first);
  assert.match(root.innerHTML, /data-pdf-mark=/);
  const fitStyle = annotationStyleAt(root.innerHTML, first.id);
  assert.equal(cssOffset(fitStyle, "left"), 38.4);
  assert.equal(cssOffset(fitStyle, "top"), 103.53);

  files.setPdfZoom(1);
  await waitFor(() =>
    session.zoom === 1 &&
    session.renderTask === null &&
    harness.state.renderCalls.length >= 2 &&
    root.canvas.width === 1632
  );
  await pause(25);
  const zoomStyle = annotationStyleAt(root.annotationOverlay?.innerHTML || "", first.id);
  assert.equal(cssOffset(zoomStyle, "left"), 97.92);
  assert.equal(cssOffset(zoomStyle, "top"), 264);
  assert.ok(cssOffset(zoomStyle, "width") > cssOffset(fitStyle, "width"));
  const zoomedCanvasStyle = annotationStyleAt(root.annotationOverlay?.innerHTML || "", first.id);
  assert.ok(cssOffset(zoomedCanvasStyle, "width") > cssOffset(fitStyle, "width"));

  const updated = context.window.OrbitTerminalFiles.updatePdfAnnotationNote(
    first.id,
    "updated note"
  );
  assert.equal(updated, true);
  assert.equal(session.annotations[0].note, "updated note");
  assert.match(root.innerHTML, /updated note/);
  assert.match(root.innerHTML, /存储|保存/);

  root.clickAction("preview-pdf-export-json");
  assert.equal(
    JSON.parse(context.window.OrbitTerminalFiles.pdfAnnotationJson(session)).annotations[0].note,
    "updated note"
  );

  files.closePreview();
  const reopenedStorage = createMemoryStorage(storage.dump());
  const reopened = loadPdfModule(
    createPreviewApi({ pageCount: 2 }).api,
    createPdfHarness({ pageCount: 2 }),
    { localStorage: reopenedStorage }
  );
  await reopened.files.openPreview({
    path: "/srv/notes.pdf",
    name: "notes.pdf",
    type: "file",
    size: 64
  });
  await waitFor(() => reopened.files.state.pdfPreview.phase === "ready");
  assert.equal(reopened.files.state.pdfPreview.annotations.length, 1);
  assert.equal(reopened.files.state.pdfPreview.annotations[0].note, "updated note");
  assert.equal(reopened.files.state.pdfPreview.bookmarks.length, 2);
  reopened.files.closePreview();
});

test("PDF preview is statically wired to vendored UMD assets, strict CSP and safe rendering", () => {
  const vendorRoot = path.join(rendererRoot, "vendor", "pdfjs");
  const mainSource = fs.readFileSync(
    path.join(__dirname, "..", "src", "main.cjs"),
    "utf8"
  );
  for (const file of [
    "build/pdf.min.js",
    "build/pdf.worker.min.js",
    "cmaps/Adobe-GB1-UCS2.bcmap",
    "standard_fonts/LiberationSans-Regular.ttf",
    "LICENSE",
    "README.md"
  ]) {
    assert.equal(fs.existsSync(path.join(vendorRoot, file)), true, `${file} missing`);
  }
  const license = fs.readFileSync(path.join(vendorRoot, "LICENSE"), "utf8");
  const library = fs.readFileSync(path.join(vendorRoot, "build", "pdf.min.js"), "utf8");
  const readme = fs.readFileSync(path.join(vendorRoot, "README.md"), "utf8");
  assert.match(license, /Apache License\s+Version 2\.0/);
  assert.match(library, /3\.11\.174/);
  assert.match(readme, /pdfjs-dist` `3\.11\.174`/);

  assert.match(indexHtml, /script-src 'self'/);
  assert.doesNotMatch(indexHtml, /unsafe-eval/);
  assert.match(indexHtml, /worker-src 'self'/);
  assert.match(indexHtml, /connect-src 'self' http:\/\/127\.0\.0\.1:\*/);
  assert.doesNotMatch(indexHtml, /connect-src[^;]*file:/);
  assert.match(indexHtml, /font-src 'self' data:/);
  assert.match(mainSource, /protocol\.registerSchemesAsPrivileged/);
  assert.match(mainSource, /protocol\.handle\(RENDERER_SCHEME/);
  assert.match(mainSource, /mainWindow\.loadURL\(`\$\{RENDERER_SCHEME\}:\/\/\$\{RENDERER_HOST\}\/index\.html`\)/);
  assert.doesNotMatch(mainSource, /webSecurity:\s*false/);
  assert.match(
    indexHtml,
    /vendor\/pdfjs\/build\/pdf\.min\.js[\s\S]*terminal-files\.js/
  );
  assert.match(rendererSource, /PDF_CMAP_PATH = "\.\/vendor\/pdfjs\/cmaps\/"/);
  assert.match(rendererSource, /PDF_STANDARD_FONTS_PATH = "\.\/vendor\/pdfjs\/standard_fonts\/"/);
  assert.match(rendererSource, /PDF_WORKER_PATH = "\.\/vendor\/pdfjs\/build\/pdf\.worker\.min\.js"/);
  assert.match(rendererSource, /isEvalSupported: false/);
  assert.match(rendererSource, /enableXfa: false/);
  assert.match(rendererSource, /\/node\/files\/read/);
  assert.match(rendererSource, /new WorkerConstructor\(workerUrl\)/);
  assert.match(rendererSource, /ResizeObserver/);
  assert.match(rendererSource, /devicePixelRatio/);
  assert.match(rendererSource, /matchMedia\(/);
  assert.match(rendererSource, /resolution: \$\{pixelRatio\}dppx/);
  assert.match(rendererSource, /\.terminate\(\)/);
  assert.match(rendererSource, /disposePdfObject\(documentProxy, "destroy"\)/);
  assert.doesNotMatch(rendererSource, /<iframe|createElement\(["']iframe["']\)/);
  assert.doesNotMatch(rendererSource, /data:application\/pdf|blob:/);
  assert.doesNotMatch(rendererSource, /window\.open\(/);
  assert.match(rendererCss, /\.tfiles-pdf-stage/);
  assert.match(rendererCss, /\.tfiles-pdf-canvas/);
  assert.match(rendererCss, /\.tfiles-pdf-toolbar/);
  assert.match(rendererCss, /\.tfiles-pdf-fallback/);
});
