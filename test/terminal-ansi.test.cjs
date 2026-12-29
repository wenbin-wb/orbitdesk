const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const source = fs.readFileSync(
  path.join(__dirname, "..", "src", "renderer", "terminal.js"),
  "utf8"
);

function loadTerminal() {
  const context = {
    window: {},
    document: {
      getElementById: () => null,
      createElement: () => ({
        appendChild() {},
        remove() {},
        setAttribute() {},
        querySelector: () => null
      }),
      body: {
        appendChild() {}
      }
    },
    navigator: {
      clipboard: {
        writeText: async () => {}
      }
    },
    requestAnimationFrame: (callback) => callback(),
    setTimeout: () => 0,
    console
  };
  vm.createContext(context);
  vm.runInContext(source, context, { filename: "terminal.js" });
  return context.window.OrbitTerminal;
}

test("ANSI parser safely escapes HTML and preserves text", () => {
  const terminal = loadTerminal();
  const input = "<img src=x onerror=alert(1)> & \"quoted\" 'single'";
  const html = terminal.ansiToHtml(input);
  assert.equal(
    html,
    "&lt;img src=x onerror=alert(1)&gt; &amp; &quot;quoted&quot; &#39;single&#39;"
  );
  assert.equal(terminal.ansiToPlain(input), input);
  assert.equal(html.includes("<img"), false);
});

test("ANSI SGR colors, reset and 256-color conversion are supported", () => {
  const terminal = loadTerminal();
  const html = terminal.ansiToHtml(
    "a \x1b[31;1mred-bold\x1b[0m plain \x1b[38;5;196mbright\x1b[39m"
  );
  assert.match(html, /<span class="ansi-bold ansi-red">red-bold<\/span>/);
  assert.match(html, / plain /);
  assert.match(html, /<span class="ansi-256-fg-196">bright<\/span>/);
  assert.equal(
    terminal.ansiToPlain("a \x1b[31mred\x1b[0m plain"),
    "a red plain"
  );
});

test("ANSI parser strips unknown sequences without leaking markup or control bytes", () => {
  const terminal = loadTerminal();
  const input = "before\x1b[2J\x1b[?25lmiddle\x1b[999;99;99mend";
  const plain = terminal.ansiToPlain(input);
  assert.equal(plain, "beforemiddleend");
  const html = terminal.ansiToHtml(input);
  assert.equal(html.includes("\x1b"), false);
  assert.equal(html.includes("<script"), false);
  assert.match(html, /^beforemiddle/);
});

test("terminal preserves plain output for prompt and unicode", () => {
  const terminal = loadTerminal();
  const value = "root@orbit:~# echo '你好，星轨'\n✓ ready";
  assert.equal(terminal.ansiToPlain(value), value);
  assert.ok(terminal.ANSI_COLORS.includes("ansi-cyan"));
  assert.equal(terminal.MAX_HISTORY_LINES, 2500);
});
