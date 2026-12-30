const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");

const projectRoot = path.resolve(__dirname, "..");
const packageVersion = JSON.parse(
  fs.readFileSync(path.join(projectRoot, "package.json"), "utf8")
).version;
let appPath = process.env.ORBITDESK_APP || (
  process.platform === "darwin"
    ? (
        fs.existsSync(path.join(projectRoot, `build/OrbitDesk-${process.arch}.app`))
          ? path.join(projectRoot, `build/OrbitDesk-${process.arch}.app`)
          : path.join(projectRoot, "build/OrbitDesk.app")
      )
    : path.join(projectRoot, `build/OrbitDesk-${process.platform}-${process.arch}`)
);

function findExecutable(applicationPath) {
  const candidates = process.platform === "darwin"
    ? ["OrbitDesk", "Electron"].map((name) =>
        path.join(applicationPath, "Contents/MacOS", name)
      )
    : process.platform === "win32"
      ? [path.join(applicationPath, "OrbitDesk.exe")]
      : [path.join(applicationPath, "OrbitDesk")];
  return process.env.ORBITDESK_EXECUTABLE ||
    candidates.find((candidate) => fs.existsSync(candidate));
}

function getFreePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const port = server.address().port;
      server.close(() => resolve(port));
    });
  });
}

function buildSmokePdf(text) {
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

function httpGetJson(url) {
  return new Promise((resolve, reject) => {
    const request = http.get(url, (response) => {
      let body = "";
      response.setEncoding("utf8");
      response.on("data", (chunk) => {
        body += chunk;
      });
      response.on("end", () => {
        try {
          resolve(JSON.parse(body));
        } catch (error) {
          reject(error);
        }
      });
    });
    request.on("error", reject);
  });
}

async function waitForPage(port, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const targets = await httpGetJson(`http://127.0.0.1:${port}/json/list`);
      const page = targets.find((target) =>
        target.type === "page" &&
        String(target.url || "").endsWith("/index.html") &&
        String(target.title || "").includes("OrbitDesk")
      );
      if (page) return page;
    } catch {}
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  throw new Error("OrbitDesk did not expose a CDP page");
}

function connectCdp(webSocketDebuggerUrl) {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(webSocketDebuggerUrl);
    const pending = new Map();
    const errors = [];
    let sequence = 0;

    socket.addEventListener("message", (event) => {
      const message = JSON.parse(event.data);
      if (message.id && pending.has(message.id)) {
        pending.get(message.id)(message);
        pending.delete(message.id);
      } else if (message.method === "Runtime.exceptionThrown") {
        errors.push(
          `${message.params.exceptionDetails.text}: ${
            message.params.exceptionDetails.exception?.description || ""
          }`
        );
      } else if (message.method === "Runtime.consoleAPICalled" &&
                 message.params.type === "error") {
        errors.push(
          message.params.args.map((arg) => arg.value ?? arg.description ?? "").join(" ")
        );
      }
    });

    socket.addEventListener("open", () => {
      const send = (method, params = {}) => new Promise((resolveCommand) => {
        const id = ++sequence;
        pending.set(id, resolveCommand);
        socket.send(JSON.stringify({ id, method, params }));
      });
      resolve({ socket, send, errors });
    });

    socket.addEventListener("error", () => reject(new Error("CDP connection failed")));
  });
}

async function main() {
  const executable = findExecutable(appPath);
  if (!executable) {
    throw new Error(`packaged executable not found under: ${appPath}`);
  }
  appPath = path.resolve(appPath);

  const temporaryRoot = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-smoke-"));
  const home = path.join(temporaryRoot, "home");
  const temp = path.join(temporaryRoot, "tmp");
  const userData = path.join(temporaryRoot, "user-data");
  for (const directory of [home, temp, userData]) {
    fs.mkdirSync(directory, { recursive: true });
  }
  const isolatedServicePort = await getFreePort();
  fs.writeFileSync(
    path.join(userData, "config.json"),
    `${JSON.stringify({ gmServerPort: isolatedServicePort }, null, 2)}\n`,
    { mode: 0o600 }
  );

  const debuggingPort = await getFreePort();
  const child = spawn(executable, [
    `--user-data-dir=${userData}`,
    `--remote-debugging-port=${debuggingPort}`,
    "--remote-allow-origins=*",
    "--proxy-server=http://127.0.0.1:9",
    "--proxy-bypass-list=127.0.0.1;localhost",
    "--host-resolver-rules=MAP * 0.0.0.0, EXCLUDE localhost",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-domain-reliability",
    "--disable-sync",
    "--no-first-run",
    "--no-default-browser-check"
  ], {
    env: {
      ...process.env,
      HOME: home,
      TMPDIR: temp,
      ORBITDESK_DEBUG: "1"
    },
    stdio: ["ignore", "pipe", "pipe"]
  });

  child.stdout.resume();
  child.stderr.resume();

  const stopChild = async () => {
    if (child.exitCode !== null || child.signalCode !== null) return;
    child.kill("SIGTERM");
    await Promise.race([
      new Promise((resolve) => child.once("exit", resolve)),
      new Promise((resolve) => setTimeout(resolve, 1200))
    ]);
    if (child.exitCode === null && child.signalCode === null) {
      child.kill("SIGKILL");
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  };

  const removeTemporaryRoot = async () => {
    for (let attempt = 0; attempt < 30; attempt += 1) {
      try {
        fs.rmSync(temporaryRoot, { recursive: true, force: true });
        return;
      } catch {
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    }
    throw new Error(`unable to remove temporary directory: ${temporaryRoot}`);
  };

  try {
    const page = await waitForPage(debuggingPort);
    const { socket, send, errors } = await connectCdp(page.webSocketDebuggerUrl);
    await send("Runtime.enable");
    await send("Page.enable");

    const evaluate = async (expression) => {
      let timeoutId = null;
      try {
        const response = await Promise.race([
          send("Runtime.evaluate", {
            expression,
            returnByValue: true,
            awaitPromise: true
          }),
          new Promise((_, reject) => {
            timeoutId = setTimeout(() => {
              reject(new Error(
                `CDP evaluate timed out: ${String(expression).slice(0, 240)}`
              ));
            }, 20000);
            timeoutId.unref?.();
          })
        ]);
        if (response.result?.exceptionDetails) {
          throw new Error(response.result.exceptionDetails.text);
        }
        return response.result?.result?.value;
      } finally {
        if (timeoutId) clearTimeout(timeoutId);
      }
    };

    await evaluate(`(() => {
      if (window.__smokeConfirmObserver) return true;
      const clickConfirm = () => {
        if (window.__smokeAutoConfirm === false) return;
        for (const button of document.querySelectorAll(
          '.od-confirm-overlay [data-od-desktop-confirm="ok"], .od-confirm-overlay [data-od-confirm="ok"]'
        )) {
          button.click();
        }
      };
      const observer = new MutationObserver(clickConfirm);
      observer.observe(document.documentElement, { childList: true, subtree: true });
      window.__smokeConfirmObserver = observer;
      return true;
    })()`);

    const screenshotDir = String(process.env.ORBITDESK_SMOKE_SCREENSHOTS || "").trim();
    const capture = async (name) => {
      if (!screenshotDir) return;
      fs.mkdirSync(screenshotDir, { recursive: true });
      const response = await send("Page.captureScreenshot", { format: "png" });
      const data = response?.result?.data;
      if (data) {
        fs.writeFileSync(
          path.join(screenshotDir, `${name}.png`),
          Buffer.from(data, "base64")
        );
      }
    };
    const soloShot = async (name, selector) => {
      if (!screenshotDir) return;
      await evaluate(`((selector) => {
        window.__smokeSoloHidden = [];
        if (!selector) return true;
        const target = document.querySelector(selector);
        if (!target) return true;
        for (const win of document.querySelectorAll(".od-window")) {
          if (win === target) continue;
          window.__smokeSoloHidden.push([win, win.style.visibility]);
          win.style.visibility = "hidden";
        }
        target.style.visibility = "";
        return true;
      })(${JSON.stringify(selector || "")})`);
      await capture(name);
      await evaluate(`(() => {
        for (const [win, value] of window.__smokeSoloHidden || []) {
          win.style.visibility = value;
        }
        delete window.__smokeSoloHidden;
        return true;
      })()`);
    };

    const waitFor = async (expression, timeoutMs = 10000) => {
      const deadline = Date.now() + timeoutMs;
      while (Date.now() < deadline) {
        const value = await evaluate(expression);
        if (value) return value;
        await new Promise((resolve) => setTimeout(resolve, 120));
      }
      throw new Error(`timed out waiting for: ${expression}`);
    };

    const click = async (selector) => {
      const clicked = await evaluate(`(() => {
        const element = document.querySelector(${JSON.stringify(selector)});
        if (!element) return false;
        element.click();
        return true;
      })()`);
      assert.equal(clicked, true, `unable to click ${selector}`);
    };

    const doubleClick = async (selector) => {
      const point = await evaluate(`(() => {
        const element = document.querySelector(${JSON.stringify(selector)});
        if (!element) return null;
        const rect = element.getBoundingClientRect();
        return {
          x: rect.left + rect.width / 2,
          y: rect.top + rect.height / 2
        };
      })()`);
      assert.ok(point, `unable to locate ${selector}`);
      await send("Input.dispatchMouseEvent", {
        type: "mouseMoved",
        x: point.x,
        y: point.y
      });
      for (const clickCount of [1, 2]) {
        await send("Input.dispatchMouseEvent", {
          type: "mousePressed",
          x: point.x,
          y: point.y,
          button: "left",
          buttons: 1,
          clickCount
        });
        await send("Input.dispatchMouseEvent", {
          type: "mouseReleased",
          x: point.x,
          y: point.y,
          button: "left",
          buttons: 0,
          clickCount
        });
      }
    };

    const clickOnceAt = async (selector) => {
      const point = await evaluate(`(() => {
        const element = document.querySelector(${JSON.stringify(selector)});
        if (!element) return null;
        const rect = element.getBoundingClientRect();
        return {
          x: rect.left + rect.width / 2,
          y: rect.top + rect.height / 2
        };
      })()`);
      assert.ok(point, `unable to locate ${selector}`);
      await send("Input.dispatchMouseEvent", {
        type: "mouseMoved",
        x: point.x,
        y: point.y
      });
      await send("Input.dispatchMouseEvent", {
        type: "mousePressed",
        x: point.x,
        y: point.y,
        button: "left",
        buttons: 1,
        clickCount: 1
      });
      await send("Input.dispatchMouseEvent", {
        type: "mouseReleased",
        x: point.x,
        y: point.y,
        button: "left",
        buttons: 0,
        clickCount: 1
      });
    };

    const keyDefinitions = {
      Enter: { code: "Enter", keyCode: 13, text: "\r" },
      Escape: { code: "Escape", keyCode: 27 },
      Tab: { code: "Tab", keyCode: 9 },
      ArrowDown: { code: "ArrowDown", keyCode: 40 },
      ArrowUp: { code: "ArrowUp", keyCode: 38 },
      ArrowLeft: { code: "ArrowLeft", keyCode: 37 },
      ArrowRight: { code: "ArrowRight", keyCode: 39 },
      Home: { code: "Home", keyCode: 36 },
      End: { code: "End", keyCode: 35 },
      Delete: { code: "Delete", keyCode: 46 },
      F2: { code: "F2", keyCode: 113 }
    };
    const pressKey = async (key, options = {}) => {
      const definition = keyDefinitions[key];
      assert.ok(definition, `unsupported key: ${key}`);
      const modifiers = options.modifiers || 0;
      await send("Input.dispatchKeyEvent", {
        type: "keyDown",
        key,
        code: definition.code,
        windowsVirtualKeyCode: definition.keyCode,
        nativeVirtualKeyCode: definition.keyCode,
        modifiers,
        text: definition.text && !modifiers ? definition.text : undefined
      });
      await send("Input.dispatchKeyEvent", {
        type: "keyUp",
        key,
        code: definition.code,
        windowsVirtualKeyCode: definition.keyCode,
        nativeVirtualKeyCode: definition.keyCode,
        modifiers
      });
    };

    const setField = async (formSelector, fieldName, value) => {
      const updated = await evaluate(`(() => {
        const form = document.querySelector(${JSON.stringify(formSelector)});
        const field = form?.elements?.[${JSON.stringify(fieldName)}];
        if (!field) return false;
        field.focus();
        if (field instanceof HTMLInputElement && field.type === "checkbox") {
          field.checked = ${Boolean(value)};
        } else {
          field.value = ${JSON.stringify(String(value))};
        }
        field.dispatchEvent(new Event("input", { bubbles: true }));
        field.dispatchEvent(new Event("change", { bubbles: true }));
        return true;
      })()`);
      assert.equal(updated, true, `unable to update ${fieldName}`);
    };

    const setValue = async (selector, value) => {
      const updated = await evaluate(`(() => {
        const field = document.querySelector(${JSON.stringify(selector)});
        if (!field) return false;
        field.focus();
        if (field instanceof HTMLInputElement &&
            (field.type === "checkbox" || field.type === "radio")) {
          field.checked = ${Boolean(value)};
        } else {
          field.value = ${JSON.stringify(String(value))};
        }
        field.dispatchEvent(new Event("input", { bubbles: true }));
        field.dispatchEvent(new Event("change", { bubbles: true }));
        return true;
      })()`);
      assert.equal(updated, true, `unable to update ${selector}`);
    };

    const contextMenu = async (selector) => {
      const opened = await evaluate(`(() => {
        const element = document.querySelector(${JSON.stringify(selector)});
        if (!element) return false;
        element.focus();
        element.dispatchEvent(new MouseEvent("contextmenu", {
          bubbles: true,
          cancelable: true,
          clientX: 120,
          clientY: 120,
          view: window
        }));
        return true;
      })()`);
      assert.equal(opened, true, `unable to open context menu for ${selector}`);
      await waitFor("document.querySelector('[data-od-menu]')?.hidden === false");
    };

    const clickMenuItem = async (label) => {
      const clicked = await evaluate(`(() => {
        const item = [...document.querySelectorAll("[data-od-menu] .od-menu-item")]
          .find((element) => element.textContent.includes(${JSON.stringify(label)}));
        if (!item || item.disabled) return false;
        item.click();
        return true;
      })()`);
      assert.equal(clicked, true, `unable to choose menu item: ${label}`);
    };

    const text = async () => evaluate("document.body?.innerText || ''");
    const waitForText = async (pattern, timeoutMs = 10000) => {
      await waitFor(
        `(${pattern.toString()}).test(document.body?.innerText || '')`,
        timeoutMs
      );
      return text();
    };

    await waitForText(/机群总览/);
    assert.equal(await evaluate("document.title"), "OrbitDesk · 星轨工作台");

    const appInfo = await evaluate("window.orbit.getAppInfo()");
    assert.equal(appInfo.name, "OrbitDesk");
    assert.equal(
      appInfo.version,
      process.env.ORBITDESK_VERSION || packageVersion
    );
    const externalBrowser = await evaluate("window.orbit.browser.externalInfo()");
    assert.equal(typeof externalBrowser?.available, "boolean");
    const autoRefreshDefault = await evaluate(
      "window.OrbitApi.multiPost('/node/autoRefresh', {})"
    );
    assert.equal(autoRefreshDefault.auto_refresh, true);
    await click('[data-action="navigate"][data-view="settings"]');
    await waitForText(/工作区设置/);
    await waitFor("document.querySelector('[data-action=\"toggle-auto-refresh\"]')?.getAttribute('aria-checked') === 'true'");
    await click('[data-action="toggle-auto-refresh"]');
    await waitFor("document.querySelector('[data-action=\"toggle-auto-refresh\"]')?.getAttribute('aria-checked') === 'false'");
    await click('[data-action="navigate"][data-view="servers"]');
    await waitForText(/机群总览/);

    let service = await evaluate("window.orbit.getServiceStatus()");
    assert.equal(service.running, true);
    assert.ok(service.gmPort > 0);
    assert.ok(service.multiPort > 0);
    const originalPort = service.gmPort;

    await click('button[data-action="open-machine-form"]');
    await waitFor('Boolean(document.querySelector(\'form[data-form="machine-form"]\'))');
    await setField("form[data-form=\"machine-form\"]", "name", "星轨测试节点");
    await setField("form[data-form=\"machine-form\"]", "ip", "192.0.2.25");
    await setField("form[data-form=\"machine-form\"]", "passwordValue", "smoke-secret-value");
    await click('button[form="machine-form"]');
    await waitForText(/星轨测试节点/);
    const parityActions = await evaluate(`(() => {
      const card = [...document.querySelectorAll('.server-card')].find((element) =>
        element.innerText.includes('星轨测试节点')
      );
      if (!card) return [];
      return ['open-desktop', 'open-terminal', 'open-server-browser', 'open-port-forwards']
        .filter((action) => card.querySelector('[data-action="' + action + '"]'));
    })()`);
    assert.deepEqual(parityActions, [
      'open-desktop',
      'open-terminal',
      'open-server-browser',
      'open-port-forwards'
    ]);
    const externalBrowserAction = await evaluate(`(() => {
      const card = [...document.querySelectorAll('.server-card')].find((element) =>
        element.innerText.includes('星轨测试节点')
      );
      return Boolean(card?.querySelector('[data-action="open-external-browser"]'));
    })()`);
    assert.equal(externalBrowserAction, true);
    const missingExternal = await evaluate(`window.orbit.browser.openExternal({
      machineId: "missing-smoke-node"
    })`);
    assert.equal(missingExternal.ok, false);
    const smokeMachines = await evaluate(`window.OrbitApi.multiPost("/node/list", {
      pageNum: 1,
      pageSize: 500,
      cond: "",
      groupId: ""
    })`);
    const smokeMachine = smokeMachines.list.find((item) => item.name === "星轨测试节点");
    assert.ok(smokeMachine?.id);
    const offlineEdit = await evaluate(`window.OrbitApi.multiPost("/node/edit", {
      id: ${JSON.stringify(smokeMachine.id)},
      name: "星轨测试节点",
      ip: "192.0.2.25",
      port: 22,
      userName: "root",
      authType: "password",
      statusState: "offline",
      lastCheckedAt: Date.now(),
      refreshError: "offline smoke probe"
    })`);
    assert.equal(offlineEdit.statusState, "offline");
    await click('[data-action="navigate"][data-view="commands"]');
    await click('[data-action="navigate"][data-view="servers"]');
    await waitForText(/星轨测试节点/);
    await waitFor("document.querySelector('[data-action=\"open-desktop\"]')?.disabled === true");
    await waitFor("document.querySelector('[data-action=\"open-terminal\"]')?.disabled === true");
    await waitFor("Boolean(document.querySelector('.server-launch-offline'))");
    await click('[data-action="open-desktop"]');
    assert.equal(await evaluate("Boolean(document.querySelector('#desktop-root'))"), false);
    await waitFor("!document.body.innerText.includes('检测中') && !document.body.innerText.includes('正在检测')", 25000);
    const diskEdit = await evaluate(`window.OrbitApi.multiPost("/node/edit", {
      id: ${JSON.stringify(smokeMachine.id)},
      name: "星轨测试节点",
      ip: "192.0.2.25",
      port: 22,
      userName: "root",
      authType: "password",
      disk: 48,
      disks: [
        {
          device: "/dev/sda1",
          mount: "/",
          totalBytes: 107374182400,
          usedBytes: 51539607552,
          availableBytes: 55784174592,
          percent: 48
        },
        {
          device: "/dev/sdb1",
          mount: "/data",
          totalBytes: 536870912000,
          usedBytes: 375809638400,
          availableBytes: 161061273600,
          percent: 70
        }
      ],
      metricsVersion: 2,
      statusState: "online",
      lastCheckedAt: Date.now()
    })`);
    assert.equal(diskEdit.id, smokeMachine.id);
    assert.equal(diskEdit.disks.length, 2);
    await click('[data-action="navigate"][data-view="commands"]');
    await waitForText(/官方模板/);
    await click('[data-action="navigate"][data-view="servers"]');
    await waitForText(/星轨测试节点/);
    await waitForText(/磁盘 · 2 盘/);
    await capture("30-classic-fleet");
    await evaluate(`(() => {
      const trigger = document.querySelector('[data-disk-trigger]');
      trigger.dispatchEvent(new MouseEvent('mouseover', { bubbles: true }));
      return true;
    })()`);
    await waitFor("Boolean(document.querySelector('#disk-tooltip') && !document.querySelector('#disk-tooltip').hidden)");
    assert.match(await evaluate("document.querySelector('#disk-tooltip').innerText"), /\/data/);
    await capture("31-classic-disk-tooltip");
    await click('[data-action="show-disk-details"]');
    await waitFor("Boolean(document.querySelector('.disk-detail-list'))");
    await new Promise((resolve) => setTimeout(resolve, 260));
    await capture("32-classic-disk-modal");
    assert.match(await text(), /\/data/);
    await click('[data-action="close-modal"]');
    await waitFor("document.querySelector('[data-action=\"open-desktop\"]')?.disabled === false");
    await click('[data-action="open-desktop"]');
    await waitFor("Boolean(document.querySelector('#desktop-root.od-desktop'))");
    await waitFor("document.querySelectorAll('[data-od-icon]').length >= 8");
    await waitFor("document.querySelectorAll('[data-od-dock-app]').length >= 6");
    await capture("01-desktop");
    await evaluate(`(() => {
      const trigger = document.querySelector('[data-od-notification-open]');
      trigger.focus();
      trigger.click();
      return true;
    })()`);
    await waitFor("document.querySelector('[data-od-notification-center]')?.hidden === false");
    await waitFor("document.querySelector('[data-od-notification-tab=\"transfers\"]')?.getAttribute('aria-selected') === 'true'");
    assert.match(
      await evaluate("document.querySelector('[data-od-notification-center]')?.innerText || ''"),
      /暂无传输任务/
    );
    await click('[data-od-notification-tab="notifications"]');
    await waitFor("document.querySelector('[data-od-notification-tab=\"notifications\"]')?.getAttribute('aria-selected') === 'true'");
    assert.match(
      await evaluate("document.querySelector('[data-od-notification-center]')?.innerText || ''"),
      /暂无通知/
    );
    await pressKey("Escape");
    await waitFor("document.querySelector('[data-od-notification-center]')?.hidden === true");
    await waitFor("document.activeElement?.matches('[data-od-notification-open]')");
    await evaluate(`(() => {
      document.querySelector('[data-od-icon="settings"]').focus();
      return true;
    })()`);
    await pressKey("Enter");
    await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"settings\"] .od-settings-app'))");
    await waitFor("document.activeElement?.classList.contains('od-window')");
    await soloShot("02-desktop-settings-desktop", '.od-window[data-app-id="settings"]');
    await click('[data-od-wallpaper-choice="dusk"]');
    await waitFor("document.querySelector('#desktop-root')?.dataset.wallpaper === 'dusk'");
    await click('[data-od-pref-reduce-motion]');
    await waitFor("document.querySelector('#desktop-root')?.dataset.reduceMotion === 'true'");
    await evaluate(`(() => {
      const button = document.querySelector('[data-od-launcher-open]');
      button.focus();
      button.click();
      return true;
    })()`);
    await waitFor("document.querySelector('[data-od-launcher]')?.hidden === false");
    await waitFor("document.activeElement?.matches('[data-od-launcher-input]')");
    await capture("03-desktop-launcher");
    assert.match(await evaluate("document.querySelector('.od-launcher-footer')?.innerText || ''"), /选择/);
    assert.match(await evaluate("document.querySelector('.od-launcher-footer')?.innerText || ''"), /打开/);
    assert.match(await evaluate("document.querySelector('.od-launcher-footer')?.innerText || ''"), /关闭/);
    const reduceMotionStyle = await evaluate(`(() => {
      const style = getComputedStyle(document.querySelector('.od-launcher-panel'));
      return {
        animationName: style.animationName,
        transitionDuration: style.transitionDuration
      };
    })()`);
    assert.equal(reduceMotionStyle.animationName, "none");
    assert.ok(reduceMotionStyle.transitionDuration.split(",").every((value) => value.trim() === "0s"));
    await evaluate(`(() => {
      const input = document.querySelector('[data-od-launcher-input]');
      input.dispatchEvent(new KeyboardEvent('keydown', {
        key: 'Escape',
        bubbles: true,
        cancelable: true,
        isComposing: true
      }));
      return true;
    })()`);
    assert.equal(await evaluate("document.querySelector('[data-od-launcher]')?.hidden"), false);
    await pressKey("Escape");
    await waitFor("document.querySelector('[data-od-launcher]')?.hidden === true");
    await waitFor("document.activeElement?.matches('[data-od-launcher-open]')");
    await click('[data-od-launcher-open]');
    await waitFor("document.activeElement?.matches('[data-od-launcher-input]')");
    assert.equal(
      await evaluate("document.querySelector('[data-od-launcher-index].is-selected')?.dataset.odLauncherIndex"),
      "0"
    );
    await pressKey("ArrowDown");
    await waitFor("document.querySelector('[data-od-launcher-index].is-selected')?.dataset.odLauncherIndex === '1'");
    await pressKey("ArrowUp");
    await waitFor("document.querySelector('[data-od-launcher-index].is-selected')?.dataset.odLauncherIndex === '0'");
    await pressKey("End");
    await waitFor(`(() => {
      const selected = document.querySelector('[data-od-launcher-index].is-selected');
      const all = document.querySelectorAll('[data-od-launcher-index]');
      return selected && all.length && selected === all[all.length - 1];
    })()`);
    await pressKey("Home");
    await waitFor("document.querySelector('[data-od-launcher-index].is-selected')?.dataset.odLauncherIndex === '0'");
    await pressKey("Tab");
    assert.equal(await evaluate("document.activeElement?.matches('[data-od-launcher-input]')"), true);
    await evaluate(`(() => {
      const input = document.querySelector('[data-od-launcher-input]');
      input.value = "壁纸";
      input.dispatchEvent(new Event('input', { bubbles: true }));
      return true;
    })()`);
    await waitFor("document.querySelectorAll('.od-launcher-result').length >= 1");
    await pressKey("Enter");
    await waitFor("document.querySelector('[data-od-launcher]')?.hidden === true");
    await waitFor("document.querySelector('#desktop-root')?.dataset.wallpaper === 'ocean'");
    await waitFor("document.activeElement?.matches('[data-od-launcher-open]')");
    await click('[data-od-wallpaper-choice="dusk"]');
    await waitFor("document.querySelector('#desktop-root')?.dataset.wallpaper === 'dusk'");
    for (const app of ['recycle', 'editor', 'store']) {
      await doubleClick(`[data-od-icon="${app}"]`);
    }
    await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"recycle\"] .od-recycle-app'))");
    await waitFor("Boolean(document.querySelector('.od-recycle-empty'))");
    await soloShot("04-desktop-recycle", '.od-window[data-app-id="recycle"]');
    await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"editor\"] .od-editor-lines'))");
    const editorInitial = await evaluate(`(() => {
      const win = document.querySelector('.od-window[data-app-id="editor"]');
      return {
        language: win?.querySelector('[data-od-editor-language]')?.textContent?.trim(),
        encoding: win?.querySelector('[data-od-editor-encoding]')?.value,
        newline: win?.querySelector('[data-od-editor-newline]')?.value,
        encodingLabel: win?.querySelector('[data-od-editor-encoding-label]')?.textContent,
        newlineLabel: win?.querySelector('[data-od-editor-newline-label]')?.textContent,
        outlineHidden: win?.querySelector('[data-od-editor-outline]')?.hidden,
        placeholderHidden: win?.querySelector('[data-od-editor-placeholder]')?.hidden,
        regexDefault: win?.querySelector('[data-od-editor-regex]')?.checked,
        wholeWordDefault: win?.querySelector('[data-od-editor-whole-word]')?.checked,
        selectionOnlyDefault: win?.querySelector('[data-od-editor-selection-only]')?.checked
      };
    })()`);
    assert.deepEqual(editorInitial, {
      language: "Plain Text",
      encoding: "utf-8",
      newline: "lf",
      encodingLabel: "UTF-8",
      newlineLabel: "LF",
      outlineHidden: true,
      placeholderHidden: false,
      regexDefault: false,
      wholeWordDefault: false,
      selectionOnlyDefault: false
    });
    const editorMarkdown = "# 发布手册\n\n```js\nconst ready = true;\n```\n\n## 检查清单\n\n- 完成";
    await setValue('.od-window[data-app-id="editor"] .od-editor-path', "/root/smoke-demo.md");
    await setValue('.od-window[data-app-id="editor"] .od-editor-text', editorMarkdown);
    await waitFor(`(() => {
      const win = document.querySelector('.od-window[data-app-id="editor"]');
      const highlight = win?.querySelector('[data-od-editor-highlight]');
      return win?.querySelector('[data-od-editor-language]')?.textContent === "Markdown" &&
        win?.querySelector('[data-od-editor-placeholder]')?.hidden === true &&
        Boolean(highlight?.querySelector('.te-token.te-heading')) &&
        Boolean(highlight?.querySelector('.te-token.te-keyword')) &&
        highlight?.textContent?.includes("发布手册");
    })()`);
    await click('[data-od-editor-outline-toggle]');
    await waitFor("document.querySelector('[data-od-editor-outline]')?.hidden === false");
    await soloShot("05-desktop-editor-outline", '.od-window[data-app-id="editor"]');
    await waitFor("document.querySelectorAll('[data-od-editor-outline] [data-od-editor-outline-line]').length === 2");
    const editorOutlineLabels = await evaluate(
      "[...document.querySelectorAll('[data-od-editor-outline] [data-od-editor-outline-line]')].map((item) => item.textContent.trim())"
    );
    assert.ok(editorOutlineLabels.some((label) => label.includes("发布手册")));
    assert.ok(editorOutlineLabels.some((label) => label.includes("检查清单")));
    await click('[data-od-editor-outline-close]');
    await waitFor("document.querySelector('[data-od-editor-outline]')?.hidden === true");
    await click('[data-od-editor-find-toggle]');
    await waitFor("document.querySelector('[data-od-editor-find]')?.hidden === false");
    await waitFor("document.activeElement?.matches('[data-od-editor-find-query]')");
    await soloShot("06-desktop-editor-find", '.od-window[data-app-id="editor"]');
    await setValue('[data-od-editor-regex]', true);
    await setValue('[data-od-editor-find-query]', "^#{1,2}\\s+.+$");
    await waitFor("document.querySelector('[data-od-editor-find-count]')?.textContent === '1 / 2'");
    await setValue('[data-od-editor-find-query]', "(");
    await waitFor("document.querySelector('[data-od-editor-find-count]')?.textContent === '正则错误'");
    await setValue('[data-od-editor-find-query]', "^#{1,2}\\s+.+$");
    await waitFor("document.querySelector('[data-od-editor-find-count]')?.textContent === '1 / 2'");
    await setValue('[data-od-editor-encoding]', "utf-8-bom");
    await waitFor("document.querySelector('[data-od-editor-encoding-label]')?.textContent === 'UTF-8 BOM'");
    await setValue('[data-od-editor-newline]', "crlf");
    await waitFor("document.querySelector('[data-od-editor-newline-label]')?.textContent === 'CRLF'");
    await click('[data-od-editor-wrap-toggle]');
    await waitFor("document.querySelector('.od-editor-text')?.classList.contains('is-wrapped')");
    await click('[data-od-editor-diff-toggle]');
    await waitFor("document.querySelector('[data-od-editor-diff]')?.hidden === false");
    await waitFor("document.querySelectorAll('.od-diff-line.is-add').length >= 1");
    assert.match(
      await evaluate("document.querySelector('[data-od-editor-diff]')?.innerText || ''"),
      /新增\s+\d+\s+行/
    );
    await click('[data-od-editor-diff-toggle]');
    await waitFor("document.querySelector('[data-od-editor-diff]')?.hidden === true");
    await setValue('.od-window[data-app-id="editor"] .od-editor-text', "cat cat cat");
    await evaluate(`(() => {
      const textarea = document.querySelector('.od-window[data-app-id="editor"] .od-editor-text');
      textarea.focus();
      textarea.setSelectionRange(0, 3);
      return true;
    })()`);
    await click('[data-od-editor-next-occurrence]');
    await waitFor("document.querySelector('[data-od-editor-multicursor-clear]')?.hidden === false");
    assert.match(
      await evaluate("document.querySelector('[data-od-editor-multicursor-clear]')?.textContent || ''"),
      /2 光标/
    );
    await evaluate(`(() => {
      const textarea = document.querySelector('.od-window[data-app-id="editor"] .od-editor-text');
      textarea.dispatchEvent(new InputEvent("beforeinput", {
        inputType: "insertText",
        data: "dog",
        bubbles: true,
        cancelable: true
      }));
      return true;
    })()`);
    await waitFor("document.querySelector('.od-window[data-app-id=\"editor\"] .od-editor-text')?.value === 'dog dog cat'");
    await evaluate(`(() => {
      const textarea = document.querySelector('.od-window[data-app-id="editor"] .od-editor-text');
      textarea.dispatchEvent(new KeyboardEvent("keydown", {
        key: "z",
        metaKey: true,
        bubbles: true,
        cancelable: true
      }));
      textarea.dispatchEvent(new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true
      }));
      return true;
    })()`);
    await waitFor("document.querySelector('.od-window[data-app-id=\"editor\"] .od-editor-text')?.value === 'cat cat cat'");
    await waitFor("document.querySelector('[data-od-editor-multicursor-layer]')?.hidden === true");
    await setValue('.od-window[data-app-id="editor"] .od-editor-text', editorMarkdown);
    await waitFor("document.querySelector('.od-window[data-app-id=\"editor\"] .od-editor-text')?.value.startsWith('# 发布手册')");
    await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"store\"] .od-app-center'))");
    await waitFor("Boolean(document.querySelector('.od-app-center-components'))");
    await waitFor("Boolean(document.querySelector('[data-od-open-components]'))");
    assert.match(
      await evaluate("document.querySelector('.od-app-center-components')?.innerText || ''"),
      /离线组件/
    );
    const appCenterLayout = await evaluate(`(() => {
      const cards = [...document.querySelectorAll('.od-window[data-app-id="store"] .od-app-card')];
      if (!cards.length) return { ok: false, reason: "no cards" };
      for (const card of cards) {
        const cardRect = card.getBoundingClientRect();
        const actions = [...card.querySelectorAll('.od-app-card-actions button')];
        if (actions.length !== 3) return { ok: false, reason: "actions count" };
        for (const action of actions) {
          const rect = action.getBoundingClientRect();
          if (rect.width <= 0 || rect.height <= 0 ||
              rect.left < cardRect.left - 1 ||
              rect.right > cardRect.right + 1 ||
              rect.top < cardRect.top - 1 ||
              rect.bottom > cardRect.bottom + 1) {
            return { ok: false, reason: "overflow" };
          }
        }
      }
      return { ok: true, count: cards.length };
    })()`);
    assert.equal(appCenterLayout.ok, true, JSON.stringify(appCenterLayout));
    await soloShot("07-desktop-app-center", '.od-window[data-app-id="store"]');
    await click('[data-od-app-pin="terminal"]');
    await waitFor("!document.querySelector('[data-od-dock-app=\"terminal\"]')");
    await click('[data-od-app-pin="terminal"]');
    await waitFor("Boolean(document.querySelector('[data-od-dock-app=\"terminal\"]'))");
    await click('[data-od-app-desktop="settings"]');
    await waitFor("!document.querySelector('[data-od-icon=\"settings\"]')");
    await click('[data-od-app-desktop="settings"]');
    await waitFor("Boolean(document.querySelector('[data-od-icon=\"settings\"]'))");
    await evaluate(`(() => {
      const button = document.querySelector('[data-od-new-shortcut]');
      button.focus();
      button.click();
      return true;
    })()`);
    await waitFor("document.querySelector('[data-od-shortcut-dialog]')?.hidden === false");
    await waitFor("document.activeElement?.matches('[data-od-shortcut-form] [name=\"name\"]')");
    assert.equal(
      await evaluate("document.querySelector('[data-od-shortcut-preview-name]')?.textContent"),
      "快捷方式名称"
    );
    assert.equal(
      await evaluate("document.querySelector('[data-od-shortcut-preview-type]')?.textContent"),
      "文件夹快捷方式"
    );
    await evaluate(`(() => {
      document.querySelector('[data-od-shortcut-form] [name="name"]').dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'Escape',
          bubbles: true,
          cancelable: true,
          isComposing: true
        })
      );
      return true;
    })()`);
    assert.equal(await evaluate("document.querySelector('[data-od-shortcut-dialog]')?.hidden"), false);
    for (let index = 0; index < 12; index += 1) {
      await pressKey("Tab");
      assert.equal(
        await evaluate("Boolean(document.activeElement?.closest('[data-od-shortcut-form]'))"),
        true
      );
    }
    await pressKey("Escape");
    await waitFor("document.querySelector('[data-od-shortcut-dialog]')?.hidden === true");
    await waitFor("document.activeElement?.matches('[data-od-new-shortcut]')");
    await click('[data-od-new-shortcut]');
    await waitFor("document.activeElement?.matches('[data-od-shortcut-form] [name=\"name\"]')");
    await click('form[data-od-shortcut-form] button[type="submit"]');
    await waitFor(`(() => {
      const form = document.querySelector('[data-od-shortcut-form]');
      return !form?.querySelector('[data-od-shortcut-error]')?.hidden &&
        document.activeElement === form?.elements?.name &&
        form?.elements?.name?.getAttribute('aria-invalid') === 'true';
    })()`);
    await setField("form[data-od-shortcut-form]", "name", "运行日志");
    await waitFor("document.querySelector('[data-od-shortcut-error]')?.hidden === true");
    await waitFor("document.querySelector('[data-od-shortcut-preview-name]')?.textContent === '运行日志'");
    assert.equal(
      await evaluate("document.querySelector('[data-od-shortcut-dialog-title]')?.textContent"),
      "运行日志"
    );
    await setField("form[data-od-shortcut-form]", "target", "var/log");
    await click('form[data-od-shortcut-form] button[type="submit"]');
    await waitFor(`(() => {
      const form = document.querySelector('[data-od-shortcut-form]');
      return document.activeElement === form?.elements?.target &&
        form?.elements?.target?.getAttribute('aria-invalid') === 'true';
    })()`);
    assert.match(
      await evaluate("document.querySelector('[data-od-shortcut-error]')?.textContent || ''"),
      /绝对路径/
    );
    await setField("form[data-od-shortcut-form]", "target", "/var/log");
    await waitFor("document.querySelector('[data-od-shortcut-error]')?.hidden === true");
    await click('[data-od-shortcut-icon-choice="code"]');
    await waitFor("document.querySelector('[data-od-shortcut-form]').elements.icon.value === 'code'");
    await waitFor("document.querySelector('[data-od-shortcut-icon-choice=\"code\"]')?.getAttribute('aria-pressed') === 'true'");
    await click('[data-od-shortcut-color-choice="#c084fc"]');
    await waitFor("document.querySelector('[data-od-shortcut-form]').elements.color.value === '#c084fc'");
    assert.equal(
      await evaluate("document.querySelector('.od-sc-preview-card')?.style.getPropertyValue('--od-shortcut-color')"),
      "#c084fc"
    );
    await setField("form[data-od-shortcut-form]", "type", "web");
    await waitFor("document.querySelector('[data-od-shortcut-preview-type]')?.textContent === '网页快捷方式'");
    assert.equal(
      await evaluate("document.querySelector('[data-od-shortcut-form]').elements.icon.value"),
      "code"
    );
    await setField("form[data-od-shortcut-form]", "type", "folder");
    await waitFor("document.querySelector('[data-od-shortcut-preview-type]')?.textContent === '文件夹快捷方式'");
    await setField("form[data-od-shortcut-form]", "groupId", "__new__");
    await waitFor(`(() => {
      const form = document.querySelector("[data-od-shortcut-form]");
      const row = form?.querySelector("[data-od-new-shortcut-group-row]");
      return row?.hidden === false &&
        form?.elements?.newGroupName?.required === true &&
        document.activeElement === form?.elements?.newGroupName;
    })()`);
    await setField("form[data-od-shortcut-form]", "newGroupName", "   ");
    await click('form[data-od-shortcut-form] button[type="submit"]');
    await waitFor(`(() => {
      const form = document.querySelector("[data-od-shortcut-form]");
      return !form?.querySelector("[data-od-shortcut-error]")?.hidden &&
        document.activeElement === form?.elements?.newGroupName &&
        form?.elements?.newGroupName?.getAttribute("aria-invalid") === "true";
    })()`);
    assert.match(
      await evaluate("document.querySelector('[data-od-shortcut-error]')?.textContent || ''"),
      /分组名称/
    );
    await setField("form[data-od-shortcut-form]", "newGroupName", "日常巡检");
    await setField("form[data-od-shortcut-form]", "pinned", true);
    await click('form[data-od-shortcut-form] button[type="submit"]');
    await waitFor("document.querySelector('[data-od-shortcut-dialog]')?.hidden === true");
    await waitFor("Boolean(document.querySelector('[data-od-shortcut]'))");
    await waitFor("Boolean(document.querySelector('[data-od-dock-shortcut]'))");
    const shortcutId = await evaluate("document.querySelector('[data-od-shortcut]')?.dataset.odShortcut");
    assert.ok(shortcutId);
    const createdShortcut = await evaluate(`(() => {
      const shortcut = window.OrbitDesktop.state.prefs.shortcuts
        .find((item) => item.id === ${JSON.stringify(shortcutId)});
      return shortcut ? { icon: shortcut.icon, color: shortcut.color, pinned: shortcut.pinned } : null;
    })()`);
    assert.deepEqual(createdShortcut, {
      icon: "code",
      color: "#c084fc",
      pinned: true
    });
    assert.equal(
      await evaluate(`(() => {
        const shortcut = window.OrbitDesktop.state.prefs.shortcuts
          .find((item) => item.id === ${JSON.stringify(shortcutId)});
        const group = window.OrbitDesktop.state.prefs.shortcutGroups
          .find((item) => item.id === shortcut?.groupId);
        return group?.name || "";
      })()`),
      "日常巡检"
    );
    await evaluate(`(() => {
      const button = document.querySelector(${JSON.stringify(`[data-od-shortcut="${shortcutId}"]`)});
      button.focus();
      button.dispatchEvent(new MouseEvent('contextmenu', {
        bubbles: true,
        cancelable: true,
        clientX: 0,
        clientY: 0,
        view: window
      }));
      return true;
    })()`);
    await waitFor("document.querySelector('[data-od-menu]')?.hidden === false");
    await waitFor("document.activeElement?.classList.contains('od-menu-item')");
    const menuRect = await evaluate(`(() => {
      const menu = document.querySelector('[data-od-menu]');
      return { left: menu.getBoundingClientRect().left, top: menu.getBoundingClientRect().top };
    })()`);
    assert.ok(menuRect.left > 0 && menuRect.top > 0);
    await pressKey("ArrowDown");
    await waitFor("document.activeElement?.textContent?.includes('编辑快捷方式')");
    await pressKey("Escape");
    await waitFor("document.querySelector('[data-od-menu]')?.hidden === true");
    await waitFor(`document.activeElement?.dataset?.odShortcut === ${JSON.stringify(shortcutId)}`);
    const keptSelectionInsideWindow = await evaluate(`(() => {
      document.querySelector('.od-window').dispatchEvent(new MouseEvent('click', {
        bubbles: true,
        cancelable: true,
        detail: 1,
        view: window
      }));
      return Boolean(document.querySelector('.od-icon.is-selected'));
    })()`);
    assert.equal(keptSelectionInsideWindow, true);
    await evaluate(`(() => {
      document.querySelector('.od-desktop-area').dispatchEvent(new MouseEvent('click', {
        bubbles: true,
        cancelable: true,
        detail: 1,
        view: window
      }));
      return true;
    })()`);
    await waitFor("!document.querySelector('.od-icon.is-selected')");
    await click('[data-od-new-shortcut]');
    await waitFor("document.querySelector('[data-od-shortcut-dialog]')?.hidden === false");
    await setField("form[data-od-shortcut-form]", "type", "command");
    await waitFor("document.querySelector('[data-od-shortcut-preview-type]')?.textContent === '命令快捷方式'");
    await setField("form[data-od-shortcut-form]", "name", "竞态命令");
    await setField("form[data-od-shortcut-form]", "target", "echo race-smoke");
    await click('form[data-od-shortcut-form] button[type="submit"]');
    await waitFor("document.querySelector('[data-od-shortcut-dialog]')?.hidden === true");
    await waitFor("window.OrbitDesktop.state.prefs.shortcuts.length === 2");
    const commandShortcutId = await evaluate(`(() => {
      return window.OrbitDesktop.state.prefs.shortcuts
        .find((shortcut) => shortcut.name === "竞态命令")?.id || "";
    })()`);
    assert.ok(commandShortcutId);
    await evaluate(`(() => {
      window.__smokeOriginalConfirm = window.confirm;
      window.__smokeOriginalMultiPost = window.OrbitApi.multiPost;
      window.__smokeRace = { calls: 0, resolveFirst: null };
      window.confirm = () => true;
      window.OrbitApi.multiPost = function(path, payload) {
        if (path === "/node/execute" && payload?.command === "echo race-smoke") {
          window.__smokeRace.calls += 1;
          if (window.__smokeRace.calls === 1) {
            return new Promise((resolve) => {
              window.__smokeRace.resolveFirst = resolve;
            });
          }
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: "fresh-output",
            stderr: ""
          });
        }
        return window.__smokeOriginalMultiPost.call(window.OrbitApi, path, payload);
      };
      return true;
    })()`);
    await evaluate(`(() => {
      document.querySelector(${JSON.stringify(`[data-od-shortcut="${commandShortcutId}"]`)}).focus();
      return true;
    })()`);
    await pressKey("Enter");
    await waitFor("document.querySelector('[data-od-shortcut-output]')?.hidden === false");
    await waitFor("Boolean(document.querySelector('.od-sc-output-loading'))");
    await waitFor("typeof window.__smokeRace.resolveFirst === 'function'");
    await click('button[data-od-shortcut-output-close]');
    await waitFor("document.querySelector('[data-od-shortcut-output]')?.hidden === true");
    await evaluate(`(() => {
      document.querySelector(${JSON.stringify(`[data-od-shortcut="${commandShortcutId}"]`)}).focus();
      return true;
    })()`);
    await pressKey("Enter");
    await waitForText(/fresh-output/);
    await evaluate(`(() => {
      window.__smokeRace.resolveFirst({
        ok: true,
        exitCode: 0,
        stdout: "stale-output",
        stderr: ""
      });
      return true;
    })()`);
    await new Promise((resolve) => setTimeout(resolve, 250));
    const raceOutput = await evaluate(`(() => ({
      body: document.body.innerText,
      stdout: window.OrbitDesktop.state.shortcutOutput?.result?.stdout || ""
    }))()`);
    assert.equal(raceOutput.body.includes("stale-output"), false);
    assert.equal(raceOutput.stdout, "fresh-output");
    await click('button[data-od-shortcut-output-close]');
    await waitFor("document.querySelector('[data-od-shortcut-output]')?.hidden === true");
    await evaluate(`(() => {
      window.OrbitApi.multiPost = window.__smokeOriginalMultiPost;
      window.confirm = window.__smokeOriginalConfirm;
      delete window.__smokeOriginalMultiPost;
      delete window.__smokeOriginalConfirm;
      delete window.__smokeRace;
      return true;
    })()`);
    await click('[data-od-settings-new-group]');
    await waitFor("document.querySelector('[data-od-group-dialog]')?.hidden === false");
    await waitFor("document.activeElement?.matches('[data-od-group-form] [name=\"groupName\"]')");
    await click('[data-od-group-form] button[type="submit"]');
    await waitFor(`(() => {
      const form = document.querySelector('[data-od-group-form]');
      return !form?.querySelector('[data-od-group-error]')?.hidden &&
        form?.elements?.groupName?.getAttribute('aria-invalid') === 'true';
    })()`);
    await setField('[data-od-group-form]', "groupName", "发布入口");
    await waitFor("document.querySelector('[data-od-group-error]')?.hidden === true");
    await click('[data-od-group-form] button[type="submit"]');
    await waitFor("document.querySelector('[data-od-group-dialog]')?.hidden === true");
    await waitFor("window.OrbitDesktop.state.prefs.shortcutGroups.length === 2");
    const shortcutGroupIds = await evaluate(`(() => {
      const groups = window.OrbitDesktop.state.prefs.shortcutGroups;
      return {
        operations: groups.find((group) => group.name === "日常巡检")?.id || "",
        release: groups.find((group) => group.name === "发布入口")?.id || ""
      };
    })()`);
    assert.ok(shortcutGroupIds.operations);
    assert.ok(shortcutGroupIds.release);
    await contextMenu(`[data-od-shortcut="${commandShortcutId}"]`);
    const moveMenuAvailable = await evaluate(
      "[...document.querySelectorAll('[data-od-menu] .od-menu-item')].some((item) => item.textContent.includes('移到分组 · 发布入口'))"
    );
    assert.equal(moveMenuAvailable, true);
    await clickMenuItem("移到分组 · 发布入口");
    await waitFor(`(() => {
      const shortcut = window.OrbitDesktop.state.prefs.shortcuts
        .find((item) => item.id === ${JSON.stringify(commandShortcutId)});
      return shortcut?.groupId === ${JSON.stringify(shortcutGroupIds.release)} &&
        Boolean(document.querySelector(${JSON.stringify(
          `[data-od-icon-group="${shortcutGroupIds.release}"] [data-od-shortcut="${commandShortcutId}"]`
        )}));
    })()`);
    await click(`[data-od-group-toggle="${shortcutGroupIds.operations}"]`);
    await waitFor(`(() => {
      const toggle = document.querySelector(${JSON.stringify(
        `[data-od-group-toggle="${shortcutGroupIds.operations}"]`
      )});
      const body = document.querySelector(${JSON.stringify(
        `[data-od-icon-group-body="${shortcutGroupIds.operations}"]`
      )});
      return toggle?.getAttribute("aria-expanded") === "false" && body?.hidden === true;
    })()`);
    await click(`[data-od-group-toggle="${shortcutGroupIds.operations}"]`);
    await waitFor(`(() => {
      const toggle = document.querySelector(${JSON.stringify(
        `[data-od-group-toggle="${shortcutGroupIds.operations}"]`
      )});
      const body = document.querySelector(${JSON.stringify(
        `[data-od-icon-group-body="${shortcutGroupIds.operations}"]`
      )});
      return toggle?.getAttribute("aria-expanded") === "true" && body?.hidden === false;
    })()`);
    await contextMenu(
      `[data-od-icon-group="${shortcutGroupIds.operations}"] .od-icon-group-head`
    );
    const groupMenuLabels = await evaluate(
      "[...document.querySelectorAll('[data-od-menu] .od-menu-item')].map((item) => item.textContent.trim())"
    );
    assert.ok(groupMenuLabels.some((label) => label.includes("整理此分组图标")));
    assert.ok(groupMenuLabels.some((label) => label.includes("校验此组快捷方式")));
    assert.ok(groupMenuLabels.some((label) => label.includes("重命名分组")));
    assert.ok(groupMenuLabels.some((label) => label.includes("删除分组")));
    await clickMenuItem("整理此分组图标");
    await waitFor("document.querySelector('[data-od-menu]')?.hidden === true");
    await click('[data-od-settings-arrange-icons]');
    await waitFor("document.querySelector('[data-od-menu]')?.hidden === true");
    await click('[data-od-settings-tab="desktop"]');
    await waitFor("document.querySelector('[data-od-settings-validate-shortcuts]')?.disabled === false");
    await evaluate(`(() => {
      window.__smokeGroupOriginalMultiPost = window.OrbitApi.multiPost;
      window.OrbitApi.multiPost = function(path, payload) {
        if (path === "/node/files/list" && payload?.path === "/var/log") {
          return Promise.resolve({ ok: true, path: "/var/log", entries: [] });
        }
        if (path === "/node/execute" &&
            String(payload?.command || "").startsWith("sh -n -c")) {
          return Promise.resolve({
            ok: true,
            exitCode: 2,
            stdout: "",
            stderr: "syntax error near unexpected token",
            durationMs: 4
          });
        }
        return window.__smokeGroupOriginalMultiPost.call(window.OrbitApi, path, payload);
      };
      return true;
    })()`);
    try {
      await click('[data-od-settings-validate-shortcuts]');
      await waitFor(`(() => {
        const validation = window.OrbitDesktop.state.shortcutValidation;
        return validation.get(${JSON.stringify(shortcutId)})?.status === "valid" &&
          validation.get(${JSON.stringify(commandShortcutId)})?.status === "invalid";
      })()`);
      await waitFor(`(() => {
        const folder = document.querySelector(${JSON.stringify(
          `[data-od-shortcut="${shortcutId}"]`
        )});
        const command = document.querySelector(${JSON.stringify(
          `[data-od-shortcut="${commandShortcutId}"]`
        )});
        return Boolean(folder?.querySelector('.od-icon-status.is-valid')) &&
          command?.classList.contains('is-invalid') &&
          command?.dataset.odShortcutInvalid === "true";
      })()`);
      assert.match(
        await evaluate(`document.querySelector(${JSON.stringify(
          `[data-od-shortcut="${commandShortcutId}"]`
        )})?.title || ""`),
        /syntax error near unexpected token/
      );
      assert.match(
        await evaluate(`document.querySelector(${JSON.stringify(
          `[data-od-icon-group="${shortcutGroupIds.release}"] .od-icon-group-invalid`
        )})?.textContent || ""`),
        /1/
      );
    } finally {
      await evaluate(`(() => {
        window.OrbitApi.multiPost = window.__smokeGroupOriginalMultiPost;
        delete window.__smokeGroupOriginalMultiPost;
        return true;
      })()`);
    }
    await evaluate(`(() => {
      window.__smokeTerminalOriginalMultiPost = window.OrbitApi.multiPost;
      window.__smokeTerminalOriginalConfirm = window.confirm;
      window.__smokeTerminalCalls = 0;
      window.OrbitApi.multiPost = function(path, payload) {
        if (path === "/cmd/list") {
          window.__smokeTerminalCalls += 1;
          return Promise.resolve({
            data: [{
              id: "cmd-smoke-disk",
              name: "磁盘体检",
              type: "command",
              content: "df -h",
              description: "查看分区占用",
              tags: ["巡检"],
              enable: 1
            }]
          });
        }
        return window.__smokeTerminalOriginalMultiPost.call(window.OrbitApi, path, payload);
      };
      window.localStorage.setItem(
        "orbitdesk:desktop:terminal-history:v1:" + ${JSON.stringify(smokeMachine.id)},
        JSON.stringify(["uptime", "df -h /"])
      );
      return true;
    })()`);
    try {
      await click('[data-od-dock-app="terminal"]');
      await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"terminal\"] .od-terminal-wrap'))");
      await waitFor("document.querySelectorAll('[data-od-terminal-tab]').length === 1");
      await soloShot("08-desktop-terminal", '.od-window[data-app-id="terminal"]');
      await click('[data-od-terminal-tab-add]');
      await waitFor("document.querySelectorAll('[data-od-terminal-tab]').length === 2");
      await waitFor("document.querySelectorAll('.od-terminal-pane:not([hidden])').length === 1");
      await click('[data-od-terminal-tab][data-od-terminal-tab=\"term_pane_1\"]');
      await waitFor("document.querySelector('[data-od-terminal-tab][data-od-terminal-tab=\"term_pane_1\"]')?.getAttribute('aria-selected') === 'true'");
      await evaluate(`(() => {
        const buttons = [...document.querySelectorAll('[data-od-terminal-tab-close]')];
        buttons[1]?.click();
        return true;
      })()`);
      await waitFor("document.querySelectorAll('[data-od-terminal-tab]').length === 1");
      await waitFor("Boolean(document.querySelector('[data-od-terminal-tab-close]')?.disabled)");
      await waitFor("window.__smokeTerminalCalls >= 1");
      await click('[data-od-terminal-drawer-toggle="history"]');
      await waitFor(`(() => {
        const drawer = document.querySelector('[data-od-terminal-drawer]');
        return drawer?.hidden === false &&
          document.querySelector('[data-od-terminal-drawer-tab="history"]')?.getAttribute('aria-selected') === 'true' &&
          document.querySelectorAll('[data-od-terminal-insert]').length === 2;
      })()`);
      await waitFor("document.activeElement?.matches('[data-od-terminal-drawer-search]')");
      await soloShot("09-desktop-terminal-drawer", '.od-window[data-app-id="terminal"]');
      assert.match(
        await evaluate("document.querySelector('[data-od-terminal-drawer-list]')?.innerText || ''"),
        /uptime/
      );
      assert.match(
        await evaluate("document.querySelector('[data-od-terminal-drawer-list]')?.innerText || ''"),
        /df -h \//
      );
      await setValue('[data-od-terminal-drawer-search]', "uptime");
      await waitFor("document.querySelectorAll('[data-od-terminal-insert]').length === 1");
      assert.match(
        await evaluate("document.querySelector('[data-od-terminal-drawer-list]')?.innerText || ''"),
        /uptime/
      );
      await setValue('[data-od-terminal-drawer-search]', "");
      await waitFor("document.querySelectorAll('[data-od-terminal-insert]').length === 2");
      await evaluate(`(() => {
        window.confirm = () => true;
        return true;
      })()`);
      await click('[data-od-terminal-history-clear]');
      await waitFor(`(() => {
        const drawer = document.querySelector('[data-od-terminal-drawer]');
        return document.querySelectorAll('[data-od-terminal-insert]').length === 0 &&
          Boolean(drawer?.querySelector('[data-od-terminal-history-clear]')?.disabled) &&
          drawer?.textContent.includes("还没有命令历史");
      })()`);
      await evaluate(`(() => {
        window.confirm = window.__smokeTerminalOriginalConfirm;
        return true;
      })()`);
      await pressKey("Escape");
      await waitFor("document.querySelector('[data-od-terminal-drawer]')?.hidden === true");
      await waitFor("document.querySelector('[data-od-terminal-drawer-toggle=\"history\"]')?.getAttribute('aria-expanded') === 'false'");
      await click('[data-od-terminal-drawer-toggle="commands"]');
      await waitFor(`(() => {
        const drawer = document.querySelector('[data-od-terminal-drawer]');
        const list = drawer?.querySelector('[data-od-terminal-drawer-list]');
        return drawer?.hidden === false &&
          document.querySelector('[data-od-terminal-drawer-tab="commands"]')?.getAttribute('aria-selected') === 'true' &&
          document.querySelectorAll('[data-od-terminal-insert]').length === 1 &&
          list?.textContent.includes("磁盘体检") &&
          list?.textContent.includes("df -h");
      })()`);
      await setValue('[data-od-terminal-drawer-search]', "不存在");
      await waitFor("(document.querySelector('[data-od-terminal-drawer-list]')?.textContent || '').includes('没有匹配的快捷命令')");
      await setValue('[data-od-terminal-drawer-search]', "磁盘");
      await waitFor("document.querySelectorAll('[data-od-terminal-insert]').length === 1");
      await setValue('[data-od-terminal-drawer-search]', "");
      const terminalCallsBeforeRefresh = await evaluate("window.__smokeTerminalCalls");
      await click('[data-od-terminal-commands-refresh]');
      await waitFor(`window.__smokeTerminalCalls > ${terminalCallsBeforeRefresh}`);
      await waitFor("document.querySelectorAll('[data-od-terminal-insert]').length === 1");
      await click('[data-od-terminal-drawer-close]');
      await waitFor("document.querySelector('[data-od-terminal-drawer]')?.hidden === true");
      await waitFor("document.querySelector('[data-od-terminal-drawer-toggle=\"commands\"]')?.getAttribute('aria-expanded') === 'false'");
    } finally {
      await evaluate(`(() => {
        window.confirm = () => true;
        window.OrbitApi.multiPost = window.__smokeTerminalOriginalMultiPost;
        delete window.__smokeTerminalOriginalMultiPost;
        delete window.__smokeTerminalCalls;
        document.querySelector('.od-window[data-app-id="terminal"] [data-od-window-action="close"]')?.click();
        return true;
      })()`);
    }
    await waitFor("!document.querySelector('.od-window[data-app-id=\"terminal\"]')");
    await evaluate(`(() => {
      if (window.__smokeTerminalOriginalConfirm) {
        window.confirm = window.__smokeTerminalOriginalConfirm;
      }
      delete window.__smokeTerminalOriginalConfirm;
      return true;
    })()`);
    await evaluate(`(() => {
      window.__smokeAiOriginalMultiPost = window.OrbitApi.multiPost;
      window.__smokeAiOriginalGmGet = window.OrbitApi.gmGet;
      window.__smokeAiOriginalConfirm = window.confirm;
      window.confirm = () => true;
      window.__smokeAiSearchCalls = [];
      window.__smokeAiSearchSlowResolve = null;
      window.__smokeTransfer = {
        slowAttempts: 0,
        slowStarted: false,
        resolveSlow: null,
        slowId: "",
        queuedId: ""
      };
      window.OrbitApi.multiPost = function(path, payload) {
        if (path === "/node/files/list") {
          const target = String(payload?.path || "/");
          const entries = target === "/root"
            ? [{
                name: "smoke-notes.txt",
                path: "/root/smoke-notes.txt",
                type: "file",
                size: 24,
                modified: "2026-12-27T12:00:00Z",
                permissions: "-rw-r--r--"
              }]
            : target === "/root/reports"
              ? [{
                  name: "nested-report.txt",
                  path: "/root/reports/nested-report.txt",
                  type: "file",
                  size: 64,
                  modified: "2026-12-27T12:00:00Z",
                  permissions: "-rw-r--r--"
                }]
              : [];
          return Promise.resolve({
            ok: true,
            path: target,
            entries
          });
        }
        if (path === "/node/files/read") {
          return Promise.resolve({
            ok: true,
            path: String(payload?.path || "/root/smoke-notes.txt"),
            content: "hello desktop ai context",
            size: 24,
            encoding: "utf-8"
          });
        }
        if (path === "/node/files/search") {
          const query = String(payload?.query || "");
          window.__smokeAiSearchCalls.push({
            id: payload?.id,
            path: payload?.path,
            query,
            maxResults: payload?.maxResults
          });
          if (query === "slow-search") {
            return new Promise((resolve) => {
              window.__smokeAiSearchSlowResolve = resolve;
            });
          }
          if (query === "boom-search") {
            return Promise.resolve({ ok: false, error: "permission denied" });
          }
          if (query === "empty-search") {
            return Promise.resolve({ ok: true, entries: [] });
          }
          if (query === "report") {
            return Promise.resolve({
              ok: true,
              limited: true,
              entries: [
                { name: "reports", path: "/root/reports", type: "directory", size: 0 },
                { name: "report.log", path: "/root/report.log", type: "file", size: 128 }
              ]
            });
          }
          return Promise.resolve({ ok: true, entries: [] });
        }
        if (path === "/node/files/upload") {
          const remote = String(payload?.remotePath || "");
          if (remote.endsWith("/slow-smoke.bin")) {
            window.__smokeTransfer.slowAttempts += 1;
            if (window.__smokeTransfer.slowAttempts === 1) {
              window.__smokeTransfer.slowStarted = true;
              return new Promise((resolve) => {
                window.__smokeTransfer.resolveSlow = resolve;
              });
            }
            return Promise.resolve({ ok: true, bytes: 77 });
          }
          return Promise.resolve({ ok: true, bytes: 5 });
        }
        return window.__smokeAiOriginalMultiPost.call(window.OrbitApi, path, payload);
      };
      window.OrbitApi.gmGet = function(path, ...args) {
        if (path === "/api/gmai/provider_list") return Promise.resolve({ items: [] });
        return window.__smokeAiOriginalGmGet.call(window.OrbitApi, path, ...args);
      };
      return true;
    })()`);
    try {
      await click('[data-od-dock-app="files"]');
      await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"files\"] [data-tf-row=\"/root/smoke-notes.txt\"]'))");
      await soloShot("10-desktop-files", '.od-window[data-app-id="files"]');
      await click('[data-tf-row="/root/smoke-notes.txt"] [data-tf-input="select-row"]');
      await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"files\"] [data-tf-action=\"send-ai\"]'))");
      await click('.od-window[data-app-id="files"] [data-tf-action="send-ai"]');
      await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"gmai\"] .od-ai-app'))");
      await waitFor("document.querySelector('.od-window[data-app-id=\"gmai\"] [data-od-ai-context-bar]')?.hidden === false");
      await soloShot("11-desktop-ai", '.od-window[data-app-id="gmai"]');
      const aiContextState = await evaluate(`(() => {
        const win = [...window.OrbitDesktop.state.windows.values()]
          .find((item) => item.appId === "gmai");
        const bar = win?.body?.querySelector("[data-od-ai-context-bar]");
        return {
          hidden: bar?.hidden,
          text: bar?.innerText || "",
          chips: win?.body?.querySelectorAll(".od-ai-context-chip").length || 0,
          context: win?.data?.contextFiles?.map((file) => ({
            name: file.name,
            path: file.path,
            content: file.content
          })) || []
        };
      })()`);
      assert.equal(aiContextState.hidden, false);
      assert.equal(aiContextState.chips, 1);
      assert.match(aiContextState.text, /随下一条消息发送/);
      assert.match(aiContextState.text, /smoke-notes\.txt/);
      assert.deepEqual(aiContextState.context, [{
        name: "smoke-notes.txt",
        path: "/root/smoke-notes.txt",
        content: "hello desktop ai context"
      }]);
      await click('[data-od-ai-context-remove="0"]');
      await waitFor("document.querySelector('[data-od-ai-context-bar]')?.hidden === true");
      assert.equal(
        await evaluate(`([...window.OrbitDesktop.state.windows.values()]
          .find((item) => item.appId === "gmai")?.data?.contextFiles || []).length`),
        0
      );
      await waitFor("document.querySelector('.od-window[data-app-id=\"gmai\"] [data-od-ai-provider] option')?.textContent === '未启用模型'");
      const aiNoModel = await evaluate(`(() => {
        const win = document.querySelector('.od-window[data-app-id="gmai"]');
        return {
          text: win?.innerText || "",
          sessionButton: Boolean(win?.querySelector("[data-od-ai-session-open]")),
          newSessionButton: Boolean(win?.querySelector("[data-od-ai-new-session]")),
          stopHidden: win?.querySelector("[data-od-ai-stop]")?.hidden
        };
      })()`);
      assert.match(aiNoModel.text, /未启用模型/);
      assert.match(aiNoModel.text, /AI 助手/);
      assert.equal(aiNoModel.sessionButton, true);
      assert.equal(aiNoModel.newSessionButton, true);
      assert.equal(aiNoModel.stopHidden, true);
      await evaluate(`(() => {
        const button = document.querySelector('[data-od-ai-session-open]');
        button.focus();
        button.click();
        return true;
      })()`);
      await waitFor("document.querySelector('[data-od-ai-session-dialog]')?.hidden === false");
      await waitFor("document.activeElement?.matches('[data-od-ai-session-new]')");
      assert.match(
        await evaluate("document.querySelector('[data-od-ai-session-dialog]')?.innerText || ''"),
        /还没有历史会话/
      );
      await pressKey("Escape");
      await waitFor("document.querySelector('[data-od-ai-session-dialog]')?.hidden === true");
      await waitFor("document.activeElement?.matches('[data-od-ai-session-open]')");

      await click('[data-tf-action="toggle-recursive-search"]');
      await waitFor("document.querySelector('[data-tf-action=\"toggle-recursive-search\"]')?.getAttribute('aria-pressed') === 'true'");
      await waitFor("(document.querySelector('[data-tf-region=\"search\"]')?.innerText || '').includes('搜索当前目录及子目录')");
      await setValue('[data-tf-input="filter"]', "slow-search");
      await waitFor("Boolean(document.querySelector('[data-tf-action=\"cancel-recursive-search\"]'))");
      await click('[data-tf-action="cancel-recursive-search"]');
      await waitFor("(document.querySelector('[data-tf-region=\"search\"]')?.innerText || '').includes('搜索已取消')");
      await evaluate(`(() => {
        window.__smokeAiSearchSlowResolve?.({
          ok: true,
          entries: [{ name: "stale-search.txt", path: "/root/stale-search.txt", type: "file", size: 1 }]
        });
        return true;
      })()`);
      await new Promise((resolve) => setTimeout(resolve, 120));
      assert.equal(
        (await evaluate("document.querySelector('.od-window[data-app-id=\"files\"]')?.innerText || ''")).includes("stale-search.txt"),
        false
      );
      await setValue('[data-tf-input="filter"]', "boom-search");
      await waitFor("(document.querySelector('[data-tf-region=\"search\"]')?.innerText || '').includes('递归搜索失败')");
      assert.match(
        await evaluate("document.querySelector('[data-tf-region=\"search\"]')?.innerText || ''"),
        /permission denied/
      );
      await setValue('[data-tf-input="filter"]', "empty-search");
      await waitFor("(document.querySelector('[data-tf-region=\"search\"]')?.innerText || '').includes('没有找到匹配项')");
      await setValue('[data-tf-input="filter"]', "report");
      await waitFor("document.querySelectorAll('[data-tf-action=\"open-search-result\"]').length === 2");
      assert.match(
        await evaluate("document.querySelector('[data-tf-region=\"search\"]')?.innerText || ''"),
        /2\+\s*项|2 项/
      );
      assert.match(
        await evaluate("document.querySelector('[data-tf-region=\"search\"]')?.innerText || ''"),
        /仅显示前 200 项/
      );
      const searchCalls = await evaluate("window.__smokeAiSearchCalls");
      assert.equal(
        searchCalls.some((call) =>
          call.id === smokeMachine.id &&
          call.path === "/root" &&
          call.query === "report" &&
          call.maxResults === 200
        ),
        true
      );
      await click('[data-tf-action="open-search-result"][data-path="/root/reports"]');
      await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"files\"] [data-tf-row=\"/root/reports/nested-report.txt\"]'))");
      await waitFor("document.querySelector('[data-tf-action=\"toggle-recursive-search\"]')?.getAttribute('aria-pressed') === 'false'");

      const editorBeforeSearch = await evaluate(`(() => {
        const win = [...window.OrbitDesktop.state.windows.values()]
          .find((item) => item.appId === "editor");
        return win ? {
          path: win.data.path || "",
          dirty: Boolean(win.data.dirty),
          pathValue: win.body.querySelector(".od-editor-path")?.value || "",
          textValue: win.body.querySelector(".od-editor-text")?.value || ""
        } : null;
      })()`);
      await click('[data-tf-action="toggle-recursive-search"]');
      await waitFor("document.querySelector('[data-tf-action=\"toggle-recursive-search\"]')?.getAttribute('aria-pressed') === 'true'");
      await setValue('[data-tf-input="filter"]', "report");
      await waitFor("document.querySelectorAll('[data-tf-action=\"open-search-result\"]').length === 2");
      await click('[data-tf-action="open-search-result"][data-path="/root/report.log"]');
      await waitFor("document.querySelector('.od-window[data-app-id=\"editor\"] .od-editor-path')?.value === '/root/report.log'");
      await waitFor("document.querySelector('.od-window[data-app-id=\"editor\"] .od-editor-text')?.value === 'hello desktop ai context'");
      await evaluate(`(() => {
        const state = ${JSON.stringify(editorBeforeSearch)};
        const win = [...window.OrbitDesktop.state.windows.values()]
          .find((item) => item.appId === "editor");
        if (!win || !state) return false;
        win.data.path = state.path;
        win.data.dirty = state.dirty;
        const pathInput = win.body.querySelector(".od-editor-path");
        if (pathInput) pathInput.value = state.pathValue;
        const textarea = win.body.querySelector(".od-editor-text");
        if (textarea) {
          textarea.value = state.textValue;
          if (state.dirty) textarea.dispatchEvent(new Event("input", { bubbles: true }));
        }
        win.data.dirty = state.dirty;
        return true;
      })()`);
      await setValue('[data-tf-input="filter"]', "");
      await waitFor("(document.querySelector('[data-tf-region=\"search\"]')?.innerText || '').includes('搜索当前目录及子目录')");
      await click('[data-tf-action="toggle-recursive-search"]');
      await waitFor("document.querySelector('[data-tf-action=\"toggle-recursive-search\"]')?.getAttribute('aria-pressed') === 'false'");

      assert.equal(
        await evaluate(`window.OrbitTerminalFiles.enqueueUploads([
          { filePath: "/tmp/slow-smoke.bin", name: "slow-smoke.bin", size: 77 },
          { filePath: "/tmp/queued-smoke.bin", name: "queued-smoke.bin", size: 5 }
        ])`),
        2
      );
      await waitFor("window.__smokeTransfer?.slowStarted === true");
      await waitFor("window.OrbitTerminalFiles.getTransferCenterSnapshot().activeCount === 2");
      const transferIds = await evaluate(`(() => {
        const snapshot = window.OrbitTerminalFiles.getTransferCenterSnapshot();
        const slow = snapshot.items.find((item) => item.name === "slow-smoke.bin");
        const queued = snapshot.items.find((item) => item.name === "queued-smoke.bin");
        window.__smokeTransfer.slowId = slow?.id || "";
        window.__smokeTransfer.queuedId = queued?.id || "";
        return { slowId: slow?.id || "", queuedId: queued?.id || "" };
      })()`);
      assert.ok(transferIds.slowId);
      assert.ok(transferIds.queuedId);
      await waitFor("(document.querySelector('[data-od-notification-open]')?.getAttribute('aria-label') || '').includes('2 个传输进行中')");
      assert.equal(
        await evaluate("Boolean(document.querySelector('[data-od-notification-open] .od-notify-badge'))"),
        true
      );
      await evaluate(`(() => {
        const trigger = document.querySelector('[data-od-notification-open]');
        trigger.focus();
        trigger.click();
        return true;
      })()`);
      await waitFor("document.querySelector('[data-od-notification-center]')?.hidden === false");
      await click('[data-od-notification-tab="transfers"]');
      await waitFor("document.querySelector('[data-od-notification-tab=\"transfers\"]')?.getAttribute('aria-selected') === 'true'");
      await waitFor("document.querySelectorAll('.od-nc-transfer').length >= 2");
      const transferCenterText = await evaluate(
        "document.querySelector('[data-od-notification-center]')?.innerText || ''"
      );
      assert.match(transferCenterText, /slow-smoke\.bin/);
      assert.match(transferCenterText, /queued-smoke\.bin/);
      assert.match(transferCenterText, /传输中/);
      assert.match(transferCenterText, /排队中/);
      await click(`[data-od-transfer-action="cancel"][data-transfer-id="${transferIds.queuedId}"]`);
      await waitFor(`window.OrbitTerminalFiles.getTransferCenterSnapshot().items.find((item) => item.id === ${JSON.stringify(transferIds.queuedId)})?.status === "cancelled"`);
      await waitFor("(document.querySelector('[data-od-notification-center]')?.innerText || '').includes('已取消')");
      await evaluate(`(() => {
        window.__smokeTransfer.resolveSlow({ ok: false, error: "link lost" });
        return true;
      })()`);
      await waitFor("window.OrbitTerminalFiles.getTransferCenterSnapshot().failedCount === 1");
      await waitFor("window.OrbitTerminalFiles.getTransferCenterSnapshot().activeCount === 0");
      await waitFor("(document.querySelector('[data-od-notification-center]')?.innerText || '').includes('link lost')");
      const retrySelector = `[data-od-transfer-action="retry"][data-transfer-id="${transferIds.slowId}"]`;
      await waitFor(`Boolean(document.querySelector(${JSON.stringify(retrySelector)}))`);
      await click(retrySelector);
      await waitFor("window.__smokeTransfer.slowAttempts === 2");
      await waitFor(`window.OrbitTerminalFiles.getTransferCenterSnapshot().items.find((item) => item.id === ${JSON.stringify(transferIds.slowId)})?.status === "completed"`);
      await waitFor("window.OrbitTerminalFiles.getTransferCenterSnapshot().failedCount === 0");
      await evaluate("window.OrbitTerminalFiles.waitForTransfersIdle()");
      await waitFor("Boolean(document.querySelector('[data-od-transfer-action=\"clear-finished\"]'))");
      await click('[data-od-transfer-action="clear-finished"]');
      await waitFor("window.OrbitTerminalFiles.getTransferCenterSnapshot().items.length === 0");
      await waitFor("window.OrbitTerminalFiles.getTransferCenterSnapshot().events.length === 0");
      await waitFor("(document.querySelector('[data-od-notification-center]')?.innerText || '').includes('暂无传输任务')");
      await pressKey("Escape");
      await waitFor("document.querySelector('[data-od-notification-center]')?.hidden === true");
      await waitFor("document.activeElement?.matches('[data-od-notification-open]')");
    } finally {
      await evaluate(`(() => {
        document.querySelector('[data-od-notification-close]')?.click();
        if (window.__smokeTransfer?.resolveSlow) {
          try {
            window.__smokeTransfer.resolveSlow({ ok: false, error: "smoke cleanup" });
          } catch {}
        }
        if (window.__smokeAiSearchSlowResolve) {
          try {
            window.__smokeAiSearchSlowResolve({ ok: true, entries: [] });
          } catch {}
        }
        window.OrbitApi.multiPost = window.__smokeAiOriginalMultiPost;
        window.OrbitApi.gmGet = window.__smokeAiOriginalGmGet;
        window.confirm = window.__smokeAiOriginalConfirm;
        delete window.__smokeAiOriginalMultiPost;
        delete window.__smokeAiOriginalGmGet;
        delete window.__smokeAiOriginalConfirm;
        delete window.__smokeAiSearchCalls;
        delete window.__smokeAiSearchSlowResolve;
        delete window.__smokeTransfer;
        document.querySelector('.od-window[data-app-id="gmai"] [data-od-window-action="close"]')?.click();
        document.querySelector('.od-window[data-app-id="files"] [data-od-window-action="close"]')?.click();
        return true;
      })()`);
    }
    await waitFor("!document.querySelector('.od-window[data-app-id=\"gmai\"]') && !document.querySelector('.od-window[data-app-id=\"files\"]')");
    await evaluate(`(() => {
      window.__smokeAiStreamOriginalGmGet = window.OrbitApi.gmGet;
      window.__smokeAiStreamOriginalGmStream = window.OrbitApi.gmStream;
      window.__smokeAiStreamOriginalGmPost = window.OrbitApi.gmPost;
      window.__smokeAiStreamCalls = [];
      window.__smokeAiToolCalls = [];
      window.OrbitApi.gmGet = function(path, ...args) {
        if (path === "/api/gmai/provider_list") {
          return Promise.resolve({
            items: [{
              id: "smoke-provider",
              name: "Smoke Model",
              provider: "openai",
              enable: 1,
              models: [{ model_id: "smoke-model", model_name: "Smoke Stream" }]
            }]
          });
        }
        return window.__smokeAiStreamOriginalGmGet.call(window.OrbitApi, path, ...args);
      };
      window.OrbitApi.gmPost = function(path, payload, ...args) {
        if (path === "/api/gmai/tool_call") {
          window.__smokeAiToolCalls.push(payload);
          return Promise.resolve({
            ok: true,
            toolKey: payload.tool_key,
            policy: "ask",
            content: "smoke tool output",
            summary: "system info collected",
            data: { source: "smoke" },
            durationMs: 3,
            truncated: false
          });
        }
        return window.__smokeAiStreamOriginalGmPost.call(window.OrbitApi, path, payload, ...args);
      };
      window.OrbitApi.gmStream = function(path, payload, streamOptions = {}) {
        const call = {
          path,
          payload,
          signal: streamOptions.signal,
          onDelta: streamOptions.onDelta,
          complete: null,
          aborted: false
        };
        window.__smokeAiStreamCalls.push(call);
        const index = window.__smokeAiStreamCalls.length;
        if (index === 1) {
          return new Promise((resolve, reject) => {
            call.onDelta?.({ reasoning: "先分析", content: "" });
            call.onDelta?.({ reasoning: "", content: "部分回答" });
            const onAbort = () => {
              call.aborted = true;
              const error = new Error("已停止生成");
              error.name = "AbortError";
              error.code = "AI_CANCELLED";
              reject(error);
            };
            if (streamOptions.signal?.aborted) onAbort();
            else streamOptions.signal?.addEventListener("abort", onAbort, { once: true });
          });
        }
        if (index >= 3) {
          return new Promise((resolve, reject) => {
            call.onDelta?.({
              reasoning: "",
              content: index === 3 ? "准备检查" : "工具结果已收到"
            });
            const onAbort = () => {
              call.aborted = true;
              const error = new Error("已停止生成");
              error.name = "AbortError";
              error.code = "AI_CANCELLED";
              reject(error);
            };
            if (streamOptions.signal?.aborted) onAbort();
            else streamOptions.signal?.addEventListener("abort", onAbort, { once: true });
            call.complete = () => {
              resolve(index === 3
                ? {
                    content: "准备检查",
                    reasoning: "",
                    toolCalls: [{
                      id: "call_smoke_system",
                      type: "function",
                      function: { name: "system_info", arguments: "{}" },
                      policy: "ask",
                      policyLabel: "始终询问",
                      supported: true,
                      requiresMachine: true,
                      risk: "read"
                    }]
                  }
                : { content: "工具执行完成，系统正常", reasoning: "" });
            };
          });
        }
        return new Promise((resolve, reject) => {
          call.onDelta?.({ reasoning: "重新思考", content: "" });
          call.onDelta?.({ reasoning: "", content: "增量一" });
          const onAbort = () => {
            call.aborted = true;
            const error = new Error("已停止生成");
            error.name = "AbortError";
            error.code = "AI_CANCELLED";
            reject(error);
          };
          if (streamOptions.signal?.aborted) onAbort();
          else streamOptions.signal?.addEventListener("abort", onAbort, { once: true });
          call.complete = () => {
            call.onDelta?.({ reasoning: "", content: "增量二" });
            resolve({
              content: "增量一增量二",
              reasoning: "重新思考",
              citations: [{ index: 1, name: "Smoke Runbook", snippet: "本地知识片段" }]
            });
          };
        });
      };
      return true;
    })()`);
    try {
      await evaluate(`(() => {
        const button = document.querySelector('[data-od-dock-app="gmai"]');
        button.focus();
        button.click();
        return true;
      })()`);
      await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"gmai\"] .od-ai-app'))");
      await waitFor("document.querySelector('[data-od-ai-provider]')?.value === 'smoke-provider'");
      await waitFor("document.querySelector('[data-od-ai-model]')?.value === 'smoke-model'");
      await waitFor("document.querySelector('[data-od-ai-session-title]')?.textContent === '新对话'");
      await setValue('.od-window[data-app-id="gmai"] [data-od-ai-input]', "验证桌面流式会话");
      await click('[data-od-ai-send]');
      await waitFor("window.__smokeAiStreamCalls.length === 1");
      await waitFor("(document.querySelector('[data-od-ai-messages]')?.innerText || '').includes('部分回答')");
      await waitFor("(document.querySelector('[data-od-ai-messages]')?.innerText || '').includes('先分析')");
      await waitFor("document.querySelector('[data-od-ai-stop]')?.hidden === false && document.querySelector('[data-od-ai-send]')?.hidden === true");
      const firstStreamPayload = await evaluate("window.__smokeAiStreamCalls[0].payload");
      assert.equal(firstStreamPayload.use_knowledge, true);
      assert.equal(firstStreamPayload.messages.at(-1).content, "验证桌面流式会话");
      await click('[data-od-ai-stop]');
      await waitFor("document.querySelector('[data-od-ai-stop]')?.hidden === true && document.querySelector('[data-od-ai-send]')?.hidden === false");
      await waitFor("(document.querySelector('[data-od-ai-messages]')?.innerText || '').includes('已停止生成')");
      assert.match(
        await evaluate("document.querySelector('[data-od-ai-messages]')?.innerText || ''"),
        /部分回答/
      );
      await waitFor("Boolean(document.querySelector('[data-od-ai-regenerate]'))");
      await waitFor("window.__smokeAiStreamCalls[0].signal?.aborted === true");
      const stoppedState = await evaluate(`(() => {
        const win = [...window.OrbitDesktop.state.windows.values()]
          .find((item) => item.appId === "gmai");
        const last = win?.data?.messages?.at(-1);
        return last ? {
          role: last.role,
          content: last.content,
          reasoning: last.reasoning,
          stopped: last.stopped,
          error: last.error,
          streaming: last.streaming
        } : null;
      })()`);
      assert.deepEqual(stoppedState, {
        role: "assistant",
        content: "部分回答",
        reasoning: "先分析",
        stopped: true,
        error: false,
        streaming: false
      });
      await evaluate(`(() => {
        window.__smokeAiStreamCalls[0].onDelta({
          content: "STALE-SHOULD-NOT-APPEAR",
          reasoning: "STALE-THOUGHT"
        });
        return true;
      })()`);
      await new Promise((resolve) => setTimeout(resolve, 120));
      const staleStreamText = await evaluate("document.querySelector('[data-od-ai-messages]')?.innerText || ''");
      assert.equal(staleStreamText.includes("STALE-SHOULD-NOT-APPEAR"), false);
      assert.equal(staleStreamText.includes("STALE-THOUGHT"), false);
      await click('[data-od-ai-regenerate]');
      await waitFor("window.__smokeAiStreamCalls.length === 2");
      await waitFor("(document.querySelector('[data-od-ai-messages]')?.innerText || '').includes('增量一')");
      await waitFor("document.querySelector('[data-od-ai-stop]')?.hidden === false");
      const regeneratedPayload = await evaluate("window.__smokeAiStreamCalls[1].payload");
      assert.equal(regeneratedPayload.messages.at(-1).role, "user");
      assert.equal(regeneratedPayload.messages.at(-1).content, "验证桌面流式会话");
      await evaluate(`(() => {
        window.__smokeAiStreamCalls[1].complete();
        return true;
      })()`);
      await waitFor("(document.querySelector('[data-od-ai-messages]')?.innerText || '').includes('增量一增量二')");
      await waitFor("(document.querySelector('[data-od-ai-messages]')?.innerText || '').includes('Smoke Runbook')");
      assert.match(
        await evaluate("document.querySelector('[data-od-ai-messages]')?.innerText || ''"),
        /本地知识片段/
      );
      await waitFor("document.querySelector('[data-od-ai-stop]')?.hidden === true");
      await waitFor("Boolean(document.querySelector('[data-od-ai-regenerate]'))");
      await evaluate(`(() => {
        const button = document.querySelector('[data-od-ai-session-open]');
        button.focus();
        button.click();
        return true;
      })()`);
      await waitFor("document.querySelector('[data-od-ai-session-dialog]')?.hidden === false");
      await waitFor("document.querySelectorAll('[data-od-ai-session-switch]').length === 1");
      await waitFor("document.activeElement?.matches('[data-od-ai-session-switch]')");
      assert.match(
        await evaluate("document.querySelector('[data-od-ai-session-dialog]')?.innerText || ''"),
        /验证桌面流式会话/
      );
      await pressKey("Escape");
      await waitFor("document.querySelector('[data-od-ai-session-dialog]')?.hidden === true");
      await waitFor("document.activeElement?.matches('[data-od-ai-session-open]')");
      await click('[data-od-ai-session-open]');
      await waitFor("document.querySelector('[data-od-ai-session-dialog]')?.hidden === false");
      await click('[data-od-ai-session-menu]');
      await waitFor("document.querySelector('[data-od-menu]')?.hidden === false");
      const aiSessionMenuLabels = await evaluate(
        "[...document.querySelectorAll('[data-od-menu] .od-menu-item')].map((item) => item.textContent.trim())"
      );
      assert.ok(aiSessionMenuLabels.some((label) => label.includes("重命名")));
      assert.ok(aiSessionMenuLabels.some((label) => label.includes("导出 JSON")));
      assert.ok(aiSessionMenuLabels.some((label) => label.includes("导出 Markdown")));
      assert.ok(aiSessionMenuLabels.some((label) => label.includes("删除会话")));
      await clickMenuItem("重命名");
      await waitFor("Boolean(document.querySelector('[data-od-ai-session-rename-form]'))");
      await waitFor("document.activeElement?.matches('[data-od-ai-session-rename-input]')");
      await setValue('[data-od-ai-session-rename-input]', "重新命名的会话");
      await click('[data-od-ai-session-rename-form] button[type="submit"]');
      await waitFor("(document.querySelector('[data-od-ai-session-list]')?.innerText || '').includes('重新命名的会话')");
      await waitFor("document.querySelector('[data-od-ai-session-title]')?.textContent === '重新命名的会话'");
      await click('[data-od-ai-session-new]');
      await waitFor("document.querySelector('[data-od-ai-session-dialog]')?.hidden === true");
      await waitFor("(document.querySelector('[data-od-ai-messages]')?.innerText || '').includes('AI 助手')");
      await waitFor("document.querySelector('[data-od-ai-session-title]')?.textContent === '新对话'");
      await click('[data-od-ai-session-open]');
      await waitFor("document.querySelector('[data-od-ai-session-dialog]')?.hidden === false");
      await waitFor("(document.querySelector('[data-od-ai-session-list]')?.innerText || '').includes('重新命名的会话')");
      await click('[data-od-ai-session-switch]');
      await waitFor("document.querySelector('[data-od-ai-session-dialog]')?.hidden === true");
      await waitFor("(document.querySelector('[data-od-ai-messages]')?.innerText || '').includes('增量一增量二')");
      await waitFor("document.querySelector('[data-od-ai-session-title]')?.textContent === '重新命名的会话'");
      await click('[data-od-ai-new-session]');
      await waitFor("document.querySelector('[data-od-ai-session-title]')?.textContent === '新对话'");
      await setValue('.od-window[data-app-id="gmai"] [data-od-ai-input]', "检查系统状态");
      await click('[data-od-ai-send]');
      await waitFor("window.__smokeAiStreamCalls.length === 3");
      await evaluate(`(() => {
        window.__smokeAiStreamCalls[2].complete();
        return true;
      })()`);
      await waitFor("Boolean(document.querySelector('[data-od-ai-tool-action=\"approve\"]'))");
      assert.match(
        await evaluate("document.querySelector('[data-od-ai-messages]')?.innerText || ''"),
        /system_info/
      );
      assert.match(
        await evaluate("document.querySelector('[data-od-ai-messages]')?.innerText || ''"),
        /始终询问/
      );
      await click('[data-od-ai-tool-action="approve"]');
      await waitFor("window.__smokeAiToolCalls.length === 1");
      const toolCallPayload = await evaluate("window.__smokeAiToolCalls[0]");
      assert.equal(toolCallPayload.tool_key, "system_info");
      assert.equal(toolCallPayload.approved, true);
      assert.equal(
        toolCallPayload.machine_id,
        await evaluate("window.OrbitDesktop.state.machineId")
      );
      await waitFor("window.__smokeAiStreamCalls.length === 4");
      const toolContinuation = await evaluate("window.__smokeAiStreamCalls[3].payload");
      assert.equal(
        toolContinuation.messages.some((message) =>
          message.role === "tool" && message.tool_call_id === "call_smoke_system"
        ),
        true
      );
      await evaluate(`(() => {
        window.__smokeAiStreamCalls[3].complete();
        return true;
      })()`);
      await waitFor("(document.querySelector('[data-od-ai-messages]')?.innerText || '').includes('工具执行完成，系统正常')");
    } finally {
      await evaluate(`(() => {
        window.OrbitApi.gmGet = window.__smokeAiStreamOriginalGmGet;
        window.OrbitApi.gmStream = window.__smokeAiStreamOriginalGmStream;
        window.OrbitApi.gmPost = window.__smokeAiStreamOriginalGmPost;
        delete window.__smokeAiStreamOriginalGmGet;
        delete window.__smokeAiStreamOriginalGmStream;
        delete window.__smokeAiStreamOriginalGmPost;
        delete window.__smokeAiStreamCalls;
        delete window.__smokeAiToolCalls;
        document.querySelector('.od-window[data-app-id="gmai"] [data-od-window-action="close"]')?.click();
        return true;
      })()`);
    }
    await waitFor("!document.querySelector('.od-window[data-app-id=\"gmai\"]')");
    await evaluate(`(() => {
      window.__smokeSystemOriginalMultiPost = window.OrbitApi.multiPost;
      const networkData = {
        ok: true,
        host: "smoke-node",
        kernel: "Linux 6.8 x86_64",
        interfaces: [
          {
            name: "eth0",
            state: "up",
            mtu: 1500,
            mac: "52:54:00:aa:bb:cc",
            flags: ["UP", "LOWER_UP"],
            addresses: [
              { family: "ipv4", address: "10.0.0.8", prefix: 24, cidr: "10.0.0.8/24", scope: "global" },
              { family: "ipv6", address: "2001:db8::8", prefix: 64, cidr: "2001:db8::8/64", scope: "global" }
            ]
          }
        ],
        dns: { servers: ["1.1.1.1"], search: ["corp.local"], options: ["ndots:2"] },
        routes: ["default via 10.0.0.1 dev eth0"],
        defaultGateways: [{ gateway: "10.0.0.1", interface: "eth0" }],
        listeners: [
          { protocol: "tcp", address: "0.0.0.0", port: 22, state: "LISTEN", process: "sshd" },
          { protocol: "tcp", address: "0.0.0.0", port: 8080, state: "LISTEN", process: "api" }
        ],
        durationMs: 12
      };
      window.OrbitApi.multiPost = function(path, payload) {
        if (path === "/node/system/network") return Promise.resolve(networkData);
        if (path === "/node/system/overview") {
          return Promise.resolve({
            ok: true,
            host: "smoke-node",
            kernel: "Linux 6.8 x86_64",
            architecture: "x86_64",
            cpuModel: "AMD EPYC 7B13",
            cores: 8,
            load: { one: 0.42, five: 0.31, fifteen: 0.18 },
            memory: {
              totalBytes: 16 * 1024 ** 3,
              availableBytes: 8 * 1024 ** 3,
              usedBytes: 8 * 1024 ** 3
            },
            swap: {
              totalBytes: 2 * 1024 ** 3,
              usedBytes: 512 * 1024 ** 2,
              freeBytes: 1536 * 1024 ** 2
            },
            gpu: [{
              name: "NVIDIA A10",
              memoryTotalBytes: 24 * 1024 ** 3,
              memoryUsedBytes: 2 * 1024 ** 3,
              driver: "535.104.05",
              temperatureC: 62,
              fanPercent: 45
            }],
            hardware: {
              host: "smoke-node",
              kernel: "Linux 6.8 x86_64",
              architecture: "x86_64",
              cpuModel: "AMD EPYC 7B13",
              cores: 8,
              memoryTotalBytes: 16 * 1024 ** 3
            },
            durationMs: 8
          });
        }
        if (path === "/node/system/storage") {
          return Promise.resolve({
            ok: true,
            mounts: [
              {
                device: "/dev/sda1",
                mountpoint: "/",
                fstype: "ext4",
                totalBytes: 100 * 1024 ** 3,
                usedBytes: 40 * 1024 ** 3,
                availableBytes: 60 * 1024 ** 3,
                usePercent: 40,
                readOnly: false,
                inodeUsePercent: 10
              },
              {
                device: "/dev/sdb1",
                mountpoint: "/mnt/data",
                fstype: "xfs",
                totalBytes: 200 * 1024 ** 3,
                usedBytes: 190 * 1024 ** 3,
                availableBytes: 10 * 1024 ** 3,
                usePercent: 95,
                readOnly: false,
                inodeUsePercent: 1
              }
            ],
            swap: {
              totalBytes: 2 * 1024 ** 3,
              usedBytes: 512 * 1024 ** 2,
              freeBytes: 1536 * 1024 ** 2
            },
            swapDevices: [{
              name: "/swapfile",
              type: "file",
              sizeBytes: 2 * 1024 ** 3,
              usedBytes: 512 * 1024 ** 2
            }],
            backups: [{
              id: "fstab-20261227120000-abcdef.bak",
              size: 2048,
              createdAt: Date.now(),
              path: "/etc/fstab",
              reload: "fstab",
              backend: "storage",
              interfaceName: ""
            }],
            durationMs: 9
          });
        }
        if (path === "/node/system/blockDevices") {
          return Promise.resolve({
            ok: true,
            devices: [
              {
                name: "sda1",
                type: "part",
                fstype: "ext4",
                sizeBytes: 100 * 1024 ** 3,
                mountpoint: "/",
                isLvm: false,
                isEncrypted: false
              },
              {
                name: "vg-data",
                type: "lvm",
                fstype: "LVM2_member",
                sizeBytes: 200 * 1024 ** 3,
                mountpoint: "",
                isLvm: true,
                isEncrypted: false
              },
              {
                name: "crypt-root",
                type: "crypt",
                fstype: "crypto_LUKS",
                sizeBytes: 50 * 1024 ** 3,
                mountpoint: "",
                isLvm: false,
                isEncrypted: true
              }
            ],
            counts: { total: 3, lvm: 1, encrypted: 1 },
            durationMs: 5
          });
        }
        if (path === "/node/system/networkConfig") {
          return Promise.resolve({
            ok: true,
            backend: "netplan",
            interfaces: [{
              name: "eth0",
              state: "up",
              addresses: [{ family: "ipv4", address: "10.0.0.8", prefix: 24, cidr: "10.0.0.8/24" }]
            }],
            configFiles: ["/etc/netplan/90-orbitdesk-eth0.yaml"],
            backups: [{
              id: "network-netplan-eth0-20261227120000-abcdef.bak",
              size: 512,
              createdAt: Date.now(),
              path: "/etc/netplan/90-orbitdesk-eth0.yaml",
              reload: "netplan",
              backend: "netplan",
              interfaceName: "eth0"
            }],
            writable: true,
            durationMs: 7
          });
        }
        if (path === "/node/system/routing") {
          return Promise.resolve({
            ok: true,
            backend: "netplan",
            vlans: [{
              name: "eth0.10",
              id: 10,
              parent: "eth0",
              state: "up",
              flags: ["UP", "LOWER_UP"]
            }],
            routes: [{
              destination: "default",
              via: "10.0.0.1",
              device: "eth0",
              metric: 100,
              protocol: "static"
            }],
            durationMs: 5
          });
        }
        if (path === "/node/system/serviceAction") {
          window.__smokeServiceActionCalled = true;
          return Promise.resolve({
            ok: true,
            unit: payload.unit,
            action: payload.action,
            active: "active",
            stdout: "",
            stderr: "",
            durationMs: 5
          });
        }
        if (path === "/node/system/containerAction") {
          return Promise.resolve({
            ok: true,
            containerId: payload.containerId,
            action: payload.action,
            stdout: "",
            stderr: "",
            durationMs: 5
          });
        }
        if (path === "/node/system/containerBatch") {
          window.__smokeContainerBatchCalled = true;
          return Promise.resolve({
            ok: true,
            action: payload.action,
            total: payload.containerIds.length,
            succeeded: payload.containerIds.length,
            failed: 0,
            results: payload.containerIds.map((containerId) => ({
              containerId,
              ok: true,
              error: "",
              output: ""
            })),
            durationMs: 5
          });
        }
        if (path === "/node/system/containerLogs") {
          return Promise.resolve({
            ok: true,
            containerId: payload.containerId,
            logs: "api started\\nlistening on 8080\\n",
            truncated: false,
            durationMs: 5
          });
        }
        if (path === "/node/system/containerLogsBatch") {
          return Promise.resolve({
            ok: true,
            total: payload.containerIds.length,
            succeeded: payload.containerIds.length,
            failed: 0,
            results: payload.containerIds.map((containerId) => ({
              containerId,
              ok: true,
              logs: "batch log for " + containerId,
              truncated: false,
              error: ""
            })),
            durationMs: 5
          });
        }
        if (path === "/node/system/compose") {
          return Promise.resolve({
            available: true,
            projects: [{
              name: "orbit-stack",
              status: "running(2)",
              configFiles: ["/srv/orbit/docker-compose.yml"],
              workingDir: "/srv/orbit"
            }],
            durationMs: 5
          });
        }
        if (path === "/node/system/composeAction") {
          window.__smokeComposeActionCalled = true;
          return Promise.resolve({
            ok: true,
            project: payload.project,
            action: payload.action,
            stdout: "",
            stderr: "",
            durationMs: 5
          });
        }
        if (path === "/node/system/composeBatch") {
          window.__smokeComposeBatchCalled = true;
          return Promise.resolve({
            ok: true,
            action: payload.action,
            total: payload.projects.length,
            succeeded: payload.projects.length,
            failed: 0,
            results: payload.projects.map((item) => ({
              project: item.project,
              ok: true,
              error: "",
              output: ""
            })),
            durationMs: 5
          });
        }
        if (path === "/node/system/containerInspect") {
          return Promise.resolve({
            ok: true,
            containerId: payload.containerId,
            name: "api",
            status: "running",
            running: true,
            image: "ghcr.io/example/api:1.2",
            restartCount: 1,
            restartPolicy: "unless-stopped",
            ipAddress: "172.18.0.5",
            workingDir: "/app",
            startedAt: "2026-12-27T10:00:00Z",
            finishedAt: "",
            durationMs: 5
          });
        }
        if (path === "/node/system/networkTest") {
          return Promise.resolve({
            ok: true,
            host: payload.host,
            dns: ["93.184.216.34 STREAM example.com"],
            ping: true,
            tcp: true,
            tcpTested: true,
            reachable: true,
            durationMs: 42
          });
        }
        if (path === "/node/system/logs") {
          if (payload.scope === "login") {
            return Promise.resolve({
              ok: true,
              scope: "login",
              sections: [
                { key: "last", title: "登录会话记录", lines: ["root pts/0 10.0.0.5 Sun Dec 27 10:00 still logged in"] },
                { key: "auth", title: "认证与 sudo 日志", lines: ["2026-12-27T10:00:01+08:00 host sshd[123]: Accepted publickey for root"] }
              ],
              lines: [
                "root pts/0 10.0.0.5 Sun Dec 27 10:00 still logged in",
                "2026-12-27T10:00:01+08:00 host sshd[123]: Accepted publickey for root"
              ],
              durationMs: 9
            });
          }
          return Promise.resolve({
            ok: true,
            scope: "system",
            sections: [],
            lines: [
              "2026-12-27T11:55:00+08:00 host sshd[123]: Failed password for root",
              "2026-12-27T11:50:00+08:00 host systemd[1]: Started nginx service"
            ],
            durationMs: 9
          });
        }
        if (path === "/node/system/time") {
          return Promise.resolve({
            ok: true,
            epoch: Math.floor(Date.now() / 1000),
            localTime: "2026-12-27 17:46:40 +0800 CST",
            utcTime: "2026-12-27 09:46:40 UTC",
            timezone: "Asia/Shanghai",
            ntpEnabled: true,
            ntpSynchronized: true,
            ntpDaemons: ["chronyd"],
            durationMs: 7
          });
        }
        if (path === "/node/system/timeSync") {
          return Promise.resolve({ ok: true, exitCode: 0, stdout: "enabled", stderr: "", error: "" });
        }
        if (path === "/node/system/timezone") {
          return Promise.resolve({ ok: true, exitCode: 0, stdout: "changed", stderr: "", error: "", timezone: payload.timezone });
        }
        if (path === "/node/system/services") {
          return Promise.resolve({
            ok: true,
            systemdAvailable: true,
            failed: [{ unit: "nginx.service", load: "loaded", active: "failed", sub: "failed", description: "A high performance web server" }],
            running: [
              { unit: "sshd.service", load: "loaded", active: "active", sub: "running", description: "OpenSSH server" },
              { unit: "docker.service", load: "loaded", active: "active", sub: "running", description: "Docker Engine" }
            ],
            docker: {
              available: true,
              error: "",
              containers: [{ id: "abc123", name: "api", image: "ghcr.io/example/api:1.2", status: "Up 2 hours", ports: "0.0.0.0:8080->8080/tcp" }]
            },
            durationMs: 11
          });
        }
        if (path === "/node/process/info") {
          return Promise.resolve({
            ok: true,
            pid: Number(payload.pid),
            ppid: 1,
            user: "root",
            state: "Ssl",
            elapsed: "10:00",
            cpu: 1.2,
            memory: 0.8,
            rssBytes: 4194304,
            vszBytes: 8388608,
            startedAt: "Sun Dec 27 09:00:00 2026",
            command: "/usr/sbin/sshd -D",
            durationMs: 5
          });
        }
        if (path === "/node/process/threads") {
          return Promise.resolve({
            ok: true,
            pid: Number(payload.pid),
            threads: [{ tid: 101, state: "Ssl", command: "sshd: worker" }],
            durationMs: 4
          });
        }
        if (path === "/node/process/connections") {
          return Promise.resolve({
            ok: true,
            pid: Number(payload.pid),
            connections: [{
              protocol: "tcp",
              state: "ESTAB",
              local: "10.0.0.8:22",
              remote: "10.0.0.5:54321",
              process: "sshd"
            }],
            durationMs: 4
          });
        }
        if (path === "/node/refreshInfo") {
          return Promise.resolve({ list: [], updated: 0, failed: 0 });
        }
        if (path === "/node/execute" && String(payload?.command || "").includes("ps -A")) {
          return Promise.resolve({
            ok: true,
            exitCode: 0,
            stdout: "  101     1  12.5  2.1 /usr/sbin/sshd -D\\n  214     1   8.2  5.6 /usr/bin/python3 app.py",
            stderr: "",
            durationMs: 6
          });
        }
        return window.__smokeSystemOriginalMultiPost.call(window.OrbitApi, path, payload);
      };
      return true;
    })()`);
    await click('[data-od-settings-tab="network"]');
    await waitForText(/网络与诊断/);
    await waitForText(/eth0/);
    assert.match(await text(), /DNS 配置/);
    assert.match(await text(), /10\.0\.0\.8\/24/);
    await evaluate(`(() => {
      const form = document.querySelector('[data-od-network-test-form]');
      form.elements.host.value = "example.com";
      form.elements.port.value = "443";
      form.elements.host.dispatchEvent(new Event('input', { bubbles: true }));
      form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
      return true;
    })()`);
    await waitForText(/诊断通过/);
    await soloShot("12-settings-network", '.od-window[data-app-id="settings"]');
    await click('[data-od-settings-tab="overview"]');
    await waitForText(/系统概览/);
    await waitForText(/NVIDIA A10/);
    assert.match(await text(), /Load Average/);
    assert.match(await text(), /温度 62°C/);
    assert.match(await text(), /风扇 45%/);
    await soloShot("13-settings-overview", '.od-window[data-app-id="settings"]');
    await click('[data-od-settings-tab="storage"]');
    await waitForText(/存储与交换/);
    await waitForText(/\/mnt\/data/);
    assert.match(await text(), /Swap/);
    assert.match(await text(), /容量告警|告警/);
    await waitForText(/块设备 \/ LVM \/ 加密卷/);
    await waitForText(/crypt-root/);
    assert.match(await text(), /LVM/);
    assert.match(await text(), /LUKS/);
    await soloShot("14-settings-storage", '.od-window[data-app-id="settings"]');
    await click('[data-od-settings-tab="network"]');
    await waitForText(/网络配置写入与回滚/);
    await waitForText(/Netplan/);
    await waitForText(/VLAN 接口/);
    await waitForText(/eth0\.10/);
    await soloShot("15-settings-network-config", '.od-window[data-app-id="settings"]');
    await click('[data-od-settings-tab="time"]');
    await waitForText(/时间与时区/);
    await waitForText(/Asia\/Shanghai/);
    assert.match(await text(), /已同步/);
    await soloShot("16-settings-time", '.od-window[data-app-id="settings"]');
    await click('[data-od-settings-tab="logs"]');
    await waitForText(/系统与登录日志/);
    await waitForText(/Failed password for root/);
    await evaluate(`(() => {
      const input = document.querySelector('[data-od-log-keyword]');
      input.value = "Failed";
      input.dispatchEvent(new Event('input', { bubbles: true }));
      return true;
    })()`);
    await waitFor("document.querySelectorAll('.od-log-row').length === 1");
    await click('[data-od-log-scope="login"]');
    await waitForText(/Accepted publickey for root/);
    await click('[data-od-log-action="mask"]');
    await waitFor("document.querySelector('.od-log-rows')?.innerText.includes('[IP]')");
    await soloShot("17-settings-logs", '.od-window[data-app-id="settings"]');
    await click('[data-od-settings-tab="services"]');
    await waitForText(/服务与端口/);
    await waitForText(/sshd\.service/);
    assert.match(await text(), /nginx\.service/);
    assert.match(await text(), /ghcr\.io\/example\/api/);
    await waitForText(/orbit-stack/);
    assert.match(await text(), /构建/);
    assert.match(await text(), /重建/);
    await soloShot("18-settings-services", '.od-window[data-app-id="settings"]');
    await evaluate(`(() => {
      window.__smokeComposeConfirm = window.confirm;
      window.confirm = () => true;
      return true;
    })()`);
    await click('[data-od-compose-action="restart"][data-od-compose-project="orbit-stack"]');
    await waitFor("window.__smokeComposeActionCalled === true");
    await evaluate(`(() => {
      window.confirm = window.__smokeComposeConfirm;
      delete window.__smokeComposeConfirm;
      delete window.__smokeComposeActionCalled;
      return true;
    })()`);
    await evaluate(`(() => {
      window.__smokeComposeBatchConfirm = window.confirm;
      window.confirm = () => true;
      return true;
    })()`);
    await click('[data-od-compose-select="orbit-stack"]');
    await waitFor("Boolean(document.querySelector('[data-od-compose-batch-action=\"restart\"]'))");
    await click('[data-od-compose-batch-action="restart"]');
    await waitFor("window.__smokeComposeBatchCalled === true");
    await evaluate(`(() => {
      window.confirm = window.__smokeComposeBatchConfirm;
      delete window.__smokeComposeBatchConfirm;
      delete window.__smokeComposeBatchCalled;
      return true;
    })()`);
    await waitFor("Boolean(document.querySelector('[data-od-container-logs=\"abc123\"]'))");
    await click('[data-od-container-logs="abc123"]');
    await waitFor("Boolean(document.querySelector('.od-sys-log-drawer'))");
    await waitForText(/listening on 8080/);
    await soloShot("19-settings-container-logs", '.od-window[data-app-id="settings"]');
    await pressKey("Escape");
    await waitFor("!document.querySelector('.od-sys-log-drawer')");
    await waitFor("Boolean(document.querySelector('[data-od-container-inspect=\"abc123\"]'))");
    await click('[data-od-container-inspect="abc123"]');
    await waitFor("Boolean(document.querySelector('.od-container-detail-drawer'))");
    await waitForText(/172\.18\.0\.5/);
    await soloShot("20-settings-container-detail", '.od-window[data-app-id="settings"]');
    await pressKey("Escape");
    await waitFor("!document.querySelector('.od-container-detail-drawer')");
    await evaluate(`(() => {
      window.__smokeContainerBatchConfirm = window.confirm;
      window.confirm = () => true;
      return true;
    })()`);
    await click('[data-od-container-select="abc123"]');
    await waitFor("Boolean(document.querySelector('[data-od-container-batch-logs]'))");
    await click('[data-od-container-batch-logs]');
    await waitFor("Boolean(document.querySelector('.od-container-batch-logs-drawer'))");
    await waitForText(/batch log for abc123/);
    await pressKey("Escape");
    await waitFor("!document.querySelector('.od-container-batch-logs-drawer')");
    await waitFor("Boolean(document.querySelector('[data-od-container-batch-action=\"restart\"]'))");
    await click('[data-od-container-batch-action="restart"]');
    await waitFor("window.__smokeContainerBatchCalled === true");
    await evaluate(`(() => {
      window.confirm = window.__smokeContainerBatchConfirm;
      delete window.__smokeContainerBatchConfirm;
      delete window.__smokeContainerBatchCalled;
      return true;
    })()`);
    await evaluate(`(() => {
      window.__smokeConfirm = window.confirm;
      window.confirm = () => true;
      return true;
    })()`);
    await click('[data-od-service-action="restart"][data-od-service-unit="sshd.service"]');
    await waitFor("window.__smokeServiceActionCalled === true");
    await evaluate(`(() => {
      window.confirm = window.__smokeConfirm;
      delete window.__smokeConfirm;
      delete window.__smokeServiceActionCalled;
      return true;
    })()`);
    await click('[data-od-settings-tab="desktop"]');
    await waitFor("Boolean(document.querySelector('[data-od-pref-option=\"windowDisplay\"]'))");
    await waitFor("Boolean(document.querySelector('[data-od-pref-notification-category=\"transfers\"]'))");
    await waitFor("Boolean(document.querySelector('[data-od-pref-mute-machine]'))");
    await soloShot("21-settings-desktop-tab", '.od-window[data-app-id="settings"]');
    await evaluate(`(() => {
      window.OrbitDesktop.openApp("docker", { newWindow: true });
      return true;
    })()`);
    await waitFor("Boolean(document.querySelector('.od-window[data-app-id=\"docker\"] .od-docker-only'))");
    await waitForText(/Docker 管理/);
    await soloShot("26-docker-app", '.od-window[data-app-id="docker"]');
    await click('.od-window[data-app-id="docker"] [data-od-window-action="close"]');
    await waitFor("!document.querySelector('.od-window[data-app-id=\"docker\"]')");
    await click('[data-od-launch-app="sysmonitor"]');
    await waitForText(/进程列表/);
    await waitFor("Boolean(document.querySelector('[data-od-process-info=\"101\"]'))");
    await soloShot("22-task-manager", '.od-window[data-app-id="sysmonitor"]');
    await click('[data-od-process-info="101"]');
    await waitFor("Boolean(document.querySelector('.od-process-detail-card'))");
    await waitForText(/\/usr\/sbin\/sshd -D/);
    await soloShot("23-task-manager-detail", '.od-window[data-app-id="sysmonitor"]');
    assert.match(await text(), /RSS/);
    await waitFor("Boolean(document.querySelector('[data-od-process-threads]'))");
    await waitForText(/sshd: worker/);
    await waitFor("Boolean(document.querySelector('[data-od-process-connections]'))");
    await waitForText(/10\.0\.0\.5:54321/);
    await pressKey("Escape");
    await waitFor("document.querySelector('[data-od-process-detail-layer]')?.hidden === true");
    await waitFor("document.activeElement?.dataset?.odProcessInfo === '101'");
    await click('.od-window[data-app-id="sysmonitor"] [data-od-window-action="close"]');
    await waitFor("!document.querySelector('.od-window[data-app-id=\"sysmonitor\"]')");
    await evaluate(`(() => {
      window.OrbitApi.multiPost = window.__smokeSystemOriginalMultiPost;
      delete window.__smokeSystemOriginalMultiPost;
      return true;
    })()`);
    await click('[data-od-pref-option="windowDisplay"][data-od-pref-value="tiled"]');
    await waitFor("document.querySelector('[data-od-pref-value=\"tiled\"]')?.classList.contains('is-active')");
    await click('[data-od-pref-option="windowDisplay"][data-od-pref-value="overlay"]');
    await waitFor("document.querySelector('[data-od-pref-value=\"overlay\"]')?.classList.contains('is-active')");
    await click('[data-od-window-overview]');
    await waitFor("Boolean(document.querySelector('.od-window-overview-panel'))");
    await waitFor("Boolean(document.querySelector('.od-wo-card-main'))");
    await capture("24-window-overview");
    await click('.od-wo-card-main');
    await waitFor("document.querySelector('[data-od-window-overview-layer]')?.hidden === true");
    await evaluate(`(() => {
      const textarea = document.querySelector('.od-editor-text');
      textarea.value = "unsaved draft";
      textarea.dispatchEvent(new Event('input', { bubbles: true }));
      window.__smokeAutoConfirm = false;
      const pathInput = document.querySelector('.od-editor-path');
      pathInput.value = "/tmp/should-not-open";
      document.querySelector('[data-od-editor-open]').click();
      return true;
    })()`);
    await waitFor("Boolean(document.querySelector('.od-confirm-overlay'))");
    await evaluate(`(() => {
      document.querySelector('.od-confirm-overlay [data-od-desktop-confirm="cancel"]')?.click();
      window.__smokeAutoConfirm = true;
      return true;
    })()`);
    await waitFor("!document.querySelector('.od-confirm-overlay')");
    await waitFor("document.querySelector('.od-editor-path')?.value === ''");
    await evaluate(`(() => {
      window.confirm = () => false;
      return true;
    })()`);
    await click('[data-od-exit]');
    await new Promise((resolve) => setTimeout(resolve, 250));
    await waitFor("Boolean(document.querySelector('#desktop-root.od-desktop'))");
    await evaluate(`(() => {
      window.confirm = () => true;
      return true;
    })()`);
    await click('[data-od-exit]');
    await waitFor("!document.querySelector('#desktop-root')");
    await click('[data-action="open-port-forwards"]');
    await waitFor("Boolean(document.querySelector('#port-forward-root .port-forward-form'))");
    await waitForText(/新建本地端口映射/);
    await new Promise((resolve) => setTimeout(resolve, 260));
    await capture("25-port-forwards-modal");
    await click('[data-action="close-modal"]');
    await waitFor("!document.querySelector('#port-forward-root')");

    const dataFileRelative = fs.readdirSync(userData, { recursive: true })
      .find((name) => String(name).endsWith("orbit-data.json"));
    assert.ok(dataFileRelative, "orbit-data.json was not persisted");
    const dataFile = path.join(userData, String(dataFileRelative));
    const persisted = fs.readFileSync(dataFile, "utf8");
    assert.match(persisted, /星轨测试节点/);
    assert.equal(persisted.includes("smoke-secret-value"), false);

    await click('[data-action="navigate"][data-view="commands"]');
    await waitForText(/官方模板/);
    await click('button[data-action="open-command-form"]');
    await waitFor('Boolean(document.querySelector(\'form[data-form="command-form"]\'))');
    await new Promise((resolve) => setTimeout(resolve, 260));
    await capture("38-modal-command-form");
    await setField("form[data-form=\"command-form\"]", "name", "磁盘体检");
    await setField("form[data-form=\"command-form\"]", "content", "df -h");
    await setField("form[data-form=\"command-form\"]", "description", "查看根分区占用");
    await setField("form[data-form=\"command-form\"]", "tags", "巡检,磁盘");
    await click('button[form="command-form"]');
    await waitForText(/磁盘体检/);
    await capture("33-classic-commands");

    await click('[data-action="navigate"][data-view="batch"]');
    await waitForText(/官方任务模板/);
    await click('button[data-action="open-task-form"]');
    await waitFor('Boolean(document.querySelector(\'form[data-form="task-form"]\'))');
    await new Promise((resolve) => setTimeout(resolve, 260));
    await capture("39-modal-task-form");
    await setField("form[data-form=\"task-form\"]", "name", "每日巡检");
    await setField("form[data-form=\"task-form\"]", "content", "uptime");
    await setField("form[data-form=\"task-form\"]", "concurrency", "2");
    await click('form[data-form="task-form"] input[name="machineIds"]');
    await click('button[form="task-form"]');
    await waitForText(/每日巡检/);
    await capture("34-classic-batch");
    await click('button[data-action="view-task"]');
    await waitForText(/执行内容/);
    await capture("35-classic-task-detail");
    await click('button[data-action="close-modal"]');

    await click('[data-action="navigate"][data-view="ai"]');
    await waitForText(/还没有 AI 供应商|还没有模型配置/);
    await click('button[data-action="open-provider-form"]');
    await waitFor('Boolean(document.querySelector(\'form[data-form="provider-form"]\'))');
    await new Promise((resolve) => setTimeout(resolve, 260));
    await capture("40-modal-provider-form");
    await setField("form[data-form=\"provider-form\"]", "name", "Local Demo Model");
    await setField("form[data-form=\"provider-form\"]", "api_key", "sk-smoke-secret-key");
    await setField("form[data-form=\"provider-form\"]", "manual_model_id", "smoke-model");
    await click('button[form="provider-form"]');
    await waitForText(/Local Demo Model/);
    await capture("36-classic-ai");
    const protectedData = fs.readFileSync(dataFile, "utf8");
    assert.equal(protectedData.includes("sk-smoke-secret-key"), false);
    assert.match(protectedData, /api_key_enc/);

    await click('[data-action="ai-tab"][data-tab="skills"]');
    await waitForText(/还没有技能|技能/);
    await click('[data-action="ai-tab"][data-tab="knowledge"]');
    await waitForText(/还没有知识源|知识源/);
    await click('[data-action="ai-tab"][data-tab="tools"]');
    await waitForText(/终端命令执行/);
    await click('[data-action="ai-tab"][data-tab="advanced"]');
    await waitForText(/启用思考/);
    await click('[data-action="ai-tab"][data-tab="chat"]');
    await waitForText(/知识库增强/);
    await waitFor("Boolean(document.querySelector('[data-action=\"toggle-chat-knowledge\"]'))");

    await click('[data-action="navigate"][data-view="settings"]');
    await waitForText(/工作区设置/);
    await waitFor("Boolean(document.querySelector('#components-center .components-header'))");
    await waitFor("Boolean(document.querySelector('[data-sync-provider-select]'))");
    for (const provider of ["webdav", "s3", "github"]) {
      await evaluate(`(() => {
        const select = document.querySelector('[data-sync-provider-select]');
        select.value = ${JSON.stringify(provider)};
        select.dispatchEvent(new Event('change', { bubbles: true }));
        return true;
      })()`);
      await waitFor(`document.querySelector('[data-sync-provider-panel="${provider}"]')?.hidden === false && [...document.querySelectorAll('[data-sync-provider-panel]')].filter((panel) => !panel.hidden).length === 1`);
    }
    await new Promise((resolve) => setTimeout(resolve, 600));
    await capture("37-classic-settings");
    const componentStatus = await evaluate("window.orbit.components.getStatus()");
    assert.equal(componentStatus.ok, true);
    assert.equal(componentStatus.components.filter((item) => item.key).length, 7);
    assert.equal(componentStatus.runtime.checks.length >= 3, true);
    const trustedKeys = await evaluate("window.orbit.components.listTrustedKeys()");
    assert.equal(trustedKeys.ok, true);
    assert.equal(Array.isArray(trustedKeys.keys), true);
    await waitFor("Boolean(document.querySelector('[data-component-trusted-keys]'))");
    assert.match(await text(), /离线扩展组件|可选运行组件/);
    await click('[data-action="set-language"][data-lang="en"]');
    await waitForText(/Workspace settings/);
    await click('[data-action="set-language"][data-lang="zh-CN"]');
    await waitForText(/工作区设置/);
    await waitFor("Boolean(document.querySelector('#general-settings'))");
    const generalBeforeComponents = await evaluate(`(() => {
      const general = document.querySelector('#general-settings');
      const components = document.querySelector('#components-center-card');
      return Boolean(general && components && (general.compareDocumentPosition(components) & Node.DOCUMENT_POSITION_FOLLOWING));
    })()`);
    assert.equal(generalBeforeComponents, true);
    await click('[data-action="toggle-auto-refresh"]');
    await waitFor("document.querySelector('[data-action=\"toggle-auto-refresh\"]')?.getAttribute('aria-checked') === 'true'");
    await click('[data-action="toggle-service"]');
    await waitFor("Boolean(document.querySelector('[data-action=\"confirm-modal\"]')) || document.querySelector('[data-action=\"toggle-service\"]')?.getAttribute('aria-label') === '启动应用后台服务'");
    if (await evaluate("Boolean(document.querySelector('[data-action=\"confirm-modal\"]'))")) {
      await click('[data-action="confirm-modal"]');
    }
    await waitFor("document.querySelector('[data-action=\"toggle-service\"]')?.getAttribute('aria-label') === '启动应用后台服务'");
    const pausedState = await evaluate(`(() => {
      const toggle = document.querySelector('[data-action="toggle-auto-refresh"]');
      return {
        disabled: toggle?.disabled === true,
        checked: toggle?.getAttribute('aria-checked') === 'true',
        paused: document.body.innerText.includes("自动刷新已暂停")
      };
    })()`);
    assert.equal(pausedState.disabled, true);
    assert.equal(pausedState.checked, true);
    assert.equal(pausedState.paused, true);
    await click('[data-action="toggle-service"]');
    await waitFor("document.querySelector('[data-action=\"toggle-service\"]')?.getAttribute('aria-label') === '停止应用后台服务'");
    await waitFor("document.querySelector('[data-action=\"toggle-auto-refresh\"]')?.getAttribute('aria-checked') === 'true'");
    await click('[data-action="toggle-auto-refresh"]');
    await waitFor("document.querySelector('[data-action=\"toggle-auto-refresh\"]')?.getAttribute('aria-checked') === 'false'");

    const deniedDownloadTargets = await evaluate(`window.orbit.prepareDownloadTargets({
      directory: "/tmp",
      policy: "rename",
      files: [{ name: "probe.txt" }]
    })`);
    assert.equal(deniedDownloadTargets.ok, false);
    assert.match(deniedDownloadTargets.error, /仅允许/);

    const keyFile = path.join(path.dirname(dataFile), "orbit-secret.key");
    assert.equal(fs.existsSync(keyFile), true);
    await click('[data-action="open-set-password"]');
    await waitFor("Boolean(document.querySelector('form[data-form=\"password-form\"]'))");
    await setField("form[data-form=\"password-form\"]", "password", "SmokePass12");
    await setField("form[data-form=\"password-form\"]", "confirm", "SmokePass12");
    await click('button[form="password-form"]');
    await waitFor("Boolean(document.querySelector('[data-action=\"open-change-password\"]'))");
    assert.equal(fs.existsSync(keyFile), false);
    const vaultDisk = fs.readFileSync(dataFile, "utf8");
    const vaultPersisted = JSON.parse(vaultDisk);
    assert.equal(vaultPersisted.vault?.algorithm, "scrypt");
    assert.match(vaultPersisted.vault?.wrappedKey || "", /^[A-Za-z0-9+/]+=*$/);
    assert.equal(vaultDisk.includes("smoke-secret-value"), false);
    assert.equal(vaultDisk.includes("sk-smoke-secret-key"), false);

    await click('[data-action="toggle-service"]');
    await waitFor("Boolean(document.querySelector('[data-action=\"confirm-modal\"]')) || document.querySelector('[data-action=\"toggle-service\"]')?.getAttribute('aria-label') === '启动应用后台服务'");
    if (await evaluate("Boolean(document.querySelector('[data-action=\"confirm-modal\"]'))")) {
      await click('[data-action="confirm-modal"]');
    }
    await waitFor("document.querySelector('[data-action=\"toggle-service\"]')?.getAttribute('aria-label') === '启动应用后台服务'");
    await click('[data-action="toggle-service"]');
    await waitForText(/工作区已锁定/);
    const lockedBusinessCall = await evaluate(`(async () => {
      try {
        await window.OrbitApi.multiPost("/node/list", {});
        return { ok: true };
      } catch (error) {
        return { ok: false, message: error.message };
      }
    })()`);
    assert.equal(lockedBusinessCall.ok, false);
    assert.match(lockedBusinessCall.message, /锁定/);

    await setField("form[data-form=\"unlock\"]", "password", "WrongPass12");
    await click('form[data-form="unlock"] button[type="submit"]');
    await waitForText(/密码错误/);
    await waitFor("document.body.innerText.includes('工作区已锁定')");
    await setField("form[data-form=\"unlock\"]", "password", "SmokePass12");
    await click('form[data-form="unlock"] button[type="submit"]');
    await waitFor("Boolean(document.querySelector('[data-action=\"open-change-password\"]'))");
    await click('[data-action="navigate"][data-view="servers"]');
    await waitForText(/星轨测试节点/);
    await click('[data-action="navigate"][data-view="settings"]');
    await waitFor("Boolean(document.querySelector('[data-action=\"open-remove-password\"]'))");
    await click('[data-action="open-remove-password"]');
    await waitFor("Boolean(document.querySelector('form[data-form=\"password-form\"]'))");
    await setField("form[data-form=\"password-form\"]", "password", "SmokePass12");
    await click('button[form="password-form"]');
    await waitFor("Boolean(document.querySelector('[data-action=\"open-set-password\"]'))");
    assert.equal(fs.existsSync(keyFile), true);
    assert.equal(fs.statSync(keyFile).mode & 0o777, 0o600);
    assert.equal(JSON.parse(fs.readFileSync(dataFile, "utf8")).vault, undefined);

    const overlapped = await evaluate(`Promise.all([
      window.orbit.stopService(),
      window.orbit.startService(${originalPort})
    ])`);
    assert.equal(overlapped[0].running, false);
    assert.equal(overlapped[1].running, true);
    assert.equal((await evaluate("window.orbit.getServiceStatus()")).running, true);

    const stopped = await evaluate("window.orbit.stopService()");
    assert.equal(stopped.running, false);
    const restarted = await evaluate(`window.orbit.startService(${originalPort})`);
    assert.equal(restarted.running, true);
    const { accessToken: _accessToken, ...safeService } = restarted;

    const smokePdf = buildSmokePdf("OrbitDesk PDF Smoke");
    const smokePdfBase64 = smokePdf.toString("base64");
    const pdfSmoke = await evaluate(`(async () => {
      const host = document.createElement("div");
      host.style.cssText = "position:fixed;left:-9999px;top:0;width:420px;height:560px;overflow:hidden";
      document.body.appendChild(host);
      const pdfBase64 = ${JSON.stringify(smokePdfBase64)};
      const bytes = ${smokePdf.length};
      const api = {
        async multiPost(route, payload) {
          if (route === "/node/files/list") {
            return { ok: true, path: payload?.path || "/", entries: [] };
          }
          if (route === "/node/files/read") {
            return {
              ok: true,
              binary: true,
              encoding: "base64",
              content: pdfBase64,
              bytes
            };
          }
          if (route === "/node/files/pdfText" || route === "/node/files/preview") {
            return {
              ok: true,
              kind: "pdf",
              name: "smoke.pdf",
              text: "OrbitDesk PDF Smoke",
              pageCount: 1,
              bytes
            };
          }
          return { ok: true };
        }
      };
      const Files = window.OrbitTerminalFiles;
      Files.mount(host, { api });
      Files.reset({ id: "pdf-smoke-node", name: "PDF Smoke" });
      const opening = Files.openPreview({
        path: "/srv/smoke.pdf",
        name: "smoke.pdf",
        type: "file",
        size: bytes
      });
      const finish = (result) => {
        Files.closePreview();
        host.remove();
        return result;
      };
      const deadline = Date.now() + 12000;
      while (Date.now() < deadline) {
        const session = Files.state.pdfPreview;
        if (["error", "encrypted", "damaged"].includes(session.phase)) {
          return finish({
            ok: false,
            phase: session.phase,
            detail: session.detail || session.error || ""
          });
        }
        const canvas = host.querySelector('[data-tf-region="pdf-canvas"]');
        if (session.phase === "ready" &&
            canvas &&
            canvas.width > 100 &&
            canvas.height > 100) {
          const context = canvas.getContext("2d");
          if (!context) {
            return finish({ ok: false, phase: "no-context" });
          }
          const pixels = context.getImageData(0, 0, canvas.width, canvas.height).data;
          let ink = 0;
          for (let index = 0; index < pixels.length; index += 4) {
            if (pixels[index] < 245 ||
                pixels[index + 1] < 245 ||
                pixels[index + 2] < 245) {
              ink += 1;
            }
          }
          if (ink > 20) {
            return finish({
              ok: true,
              phase: session.phase,
              width: canvas.width,
              height: canvas.height,
              ink,
              workerAlive: Boolean(session.worker)
            });
          }
        }
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      const session = Files.state.pdfPreview;
      return finish({
        ok: false,
        phase: session.phase,
        detail: session.detail || session.error || "timeout"
      });
    })()`);
    assert.equal(pdfSmoke.ok, true, JSON.stringify(pdfSmoke));
    assert.equal(pdfSmoke.workerAlive, true);
    assert.ok(pdfSmoke.ink > 20);

    assert.equal(errors.length, 0, `console errors: ${errors.join("\n")}`);

    socket.close();
    console.log(JSON.stringify({
      passed: true,
      title: "OrbitDesk · 星轨工作台",
      version: appInfo.version,
      service: safeService,
      app: appPath,
      checks: [
        "fleet",
        "auto-refresh-default",
        "machine-create",
        "offline-remote-gating",
        "desktop-browser-actions",
        "external-browser-mode",
        "disk-details-hover-click",
        "desktop-environment",
        "desktop-real-double-click",
        "desktop-complete-apps",
        "desktop-launcher",
        "desktop-keyboard-navigation",
        "desktop-reduced-motion",
        "desktop-notification-center",
        "desktop-transfer-center",
        "desktop-dock-customization",
        "desktop-shortcut-groups",
        "desktop-shortcut-group-actions",
        "desktop-shortcuts",
        "desktop-shortcut-validation",
        "desktop-context-menu",
        "desktop-command-race",
        "editor-syntax-search-encoding-outline",
        "editor-diff-multicursor",
        "terminal-command-drawers",
        "desktop-ai-context",
        "desktop-ai-streaming-sessions",
        "desktop-ai-tool-approval",
        "desktop-p3-terminal-tabs",
        "desktop-p3-app-center",
        "desktop-p4-notifications",
        "file-workbench-recursive-search",
        "desktop-system-center",
        "desktop-system-p2",
        "desktop-system-p3",
        "desktop-system-p4",
        "desktop-system-p5",
        "desktop-window-overview",
        "desktop-process-details",
        "desktop-p5-process-detail",
        "desktop-personalization",
        "desktop-unsaved-guard",
        "port-forward-modal",
        "credential-not-persisted",
        "commands",
        "batch-run-detail",
        "batch-concurrency",
        "ai-provider-encrypted",
        "ai-tabs",
        "chat-grounding",
        "components-center",
        "general-settings",
        "auto-refresh-pause",
        "i18n",
        "download-target-guard",
        "password-vault-lock-unlock",
        "service-overlap",
        "service-restart",
        "pdf-real-worker-canvas"
      ]
    }, null, 2));
  } finally {
    await stopChild();
    await new Promise((resolve) => setTimeout(resolve, 500));
    await removeTemporaryRoot();
  }
}

main().catch((error) => {
  console.error(error.stack || error.message);
  process.exitCode = 1;
});
