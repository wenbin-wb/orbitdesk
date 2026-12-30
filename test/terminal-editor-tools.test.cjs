const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const tools = require("../src/renderer/terminal-editor-tools.js");

test("terminal command history persists per node, deduplicates and ranks suggestions", () => {
  const data = new Map();
  const storage = {
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => data.set(key, String(value)),
    removeItem: (key) => data.delete(key)
  };
  const first = tools.createCommandHistory({
    machineId: "node-a",
    storage,
    limit: 4
  });
  first.record("ls -la");
  first.record("docker compose up -d");
  first.record("npm ci");
  first.record("  ls -la  ");
  first.record("git status");
  first.record("tail -f /var/log/syslog");
  const stored = first.list();
  assert.equal(stored.length, 4);
  assert.equal(stored[0], "tail -f /var/log/syslog");
  assert.equal(stored[1], "git status");
  assert.equal(stored[2], "ls -la");
  assert.equal(stored.includes("docker compose up -d"), false);
  assert.equal(first.suggest("np")[0], "npm ci");
  assert.equal(first.suggest("tl")[0], "tail -f /var/log/syslog");
  assert.equal(first.search("LOG")[0], "tail -f /var/log/syslog");
  assert.equal(first.remove("git status"), 3);

  const reloaded = tools.createCommandHistory({
    machineId: "node-a",
    storage,
    limit: 4
  });
  assert.deepEqual(reloaded.list(), first.list());
  assert.deepEqual(reloaded.suggest("", { limit: 2 }), first.list().slice(0, 2));
  const other = tools.createCommandHistory({ machineId: "node-b", storage });
  assert.deepEqual(other.list(), []);
  reloaded.clear();
  assert.deepEqual(reloaded.list(), []);
});

test("quick commands normalize, filter and flag risky remote operations", () => {
  const raw = {
    list: [
      {
        id: "cmd-1",
        name: "磁盘巡检",
        type: "command",
        content: "df -h && du -sh /var/log",
        intro: "查看分区与日志占用",
        tags: ["巡检", { name: "磁盘" }],
        enable: 1
      },
      {
        id: "cmd-2",
        name: "重置服务",
        type: "2",
        language: "shell",
        content: "sudo systemctl stop nginx",
        enable: true
      },
      {
        id: "cmd-3",
        name: "已禁用命令",
        content: "uptime",
        enabled: false
      },
      {
        id: "cmd-4",
        name: "重启节点",
        content: "sudo reboot"
      }
    ]
  };
  const all = tools.filterQuickCommands(raw, "");
  assert.equal(all.length, 3);
  assert.deepEqual(all[0].tags, ["巡检", "磁盘"]);
  assert.equal(all[0].risk.level, "low");
  assert.equal(all[1].type, "script");
  assert.equal(all[1].risk.level, "high");
  assert.equal(all[2].risk.level, "high");
  const filtered = tools.filterQuickCommands(raw, "日志");
  assert.equal(filtered.length, 1);
  assert.equal(filtered[0].name, "磁盘巡检");
  assert.equal(tools.detectCommandRisk("systemctl restart nginx").level, "medium");
  assert.equal(tools.detectCommandRisk("rm -rf /tmp/cache").level, "high");
  assert.equal(tools.detectCommandRisk("chmod -R 777 /srv").level, "high");
});

test("terminal path links detect absolute, quoted, home and relative paths but not URLs", () => {
  const text = [
    "打开 /var/log/nginx/access.log:42:8，",
    '或 "/tmp/my file.txt"，查看 \'~/notes/todo list.md:3\' 与 ./scripts/run.sh',
    "和 ../README.md；不要匹配 https://example.com/a/b 或 foo/bar 和 /var/log/nginx."
  ].join(" ");
  const links = tools.findPathLinks(text);
  const paths = links.map((item) => item.path);
  assert.ok(paths.includes("/var/log/nginx/access.log"));
  assert.ok(paths.includes("/tmp/my file.txt"));
  assert.ok(paths.includes("~/notes/todo list.md"));
  assert.ok(paths.includes("./scripts/run.sh"));
  assert.ok(paths.includes("../README.md"));
  assert.ok(paths.includes("/var/log/nginx"));
  assert.equal(paths.some((item) => item.includes("example.com")), false);
  assert.equal(paths.includes("foo/bar"), false);

  const absolute = links.find((item) => item.path === "/var/log/nginx/access.log");
  assert.equal(absolute.line, 42);
  assert.equal(absolute.column, 8);
  assert.equal(text.slice(absolute.start, absolute.end), "/var/log/nginx/access.log:42:8");
  const quoted = links.find((item) => item.path === "/tmp/my file.txt");
  assert.equal(quoted.quoted, true);
  assert.equal(text.slice(quoted.start, quoted.end), "/tmp/my file.txt");
  const home = links.find((item) => item.path === "~/notes/todo list.md");
  assert.equal(home.needsHomeExpansion, true);
  assert.equal(home.line, 3);
});

test("install command detection covers package managers and ignores normal commands", () => {
  const cases = [
    ["sudo -S -p '' apt-get install -y nginx", "apt-get", "install"],
    ["cd /srv/app && npm ci", "npm", "ci"],
    ["python3 -m pip install -r requirements.txt", "python3", "install"],
    ["docker compose pull api", "docker", "pull"],
    ["brew upgrade jq", "brew", "upgrade"],
    ["pacman -Syu", "pacman", "-Syu"],
    ["sudo dnf groupinstall 'Development Tools'", "dnf", "groupinstall"],
    ["env CI=1 timeout 300 pnpm install --frozen-lockfile", "pnpm", "install"]
  ];
  for (const [command, manager, action] of cases) {
    const detected = tools.detectInstallCommand(command);
    assert.equal(detected.active, true, command);
    assert.equal(detected.manager, manager, command);
    assert.equal(detected.action.toLowerCase(), action.toLowerCase(), command);
    assert.match(detected.label, /安装|更新|构建|拉取/);
  }
  for (const command of [
    "npm run build",
    "npm test",
    "git pull",
    "apt-get install --help",
    "docker ps",
    "systemctl restart nginx",
    "echo 'npm install'",
    ""
  ]) {
    assert.equal(tools.detectInstallCommand(command).active, false, command);
  }
});

test("install guard expires and cancels, while line tracker detects submitted commands", () => {
  let now = 1000;
  const guard = tools.createInstallGuard({
    now: () => now,
    timeoutMs: 60_000
  });
  assert.equal(guard.status(), null);
  const started = guard.observeCommand("sudo apt install vim");
  assert.equal(started.active, true);
  assert.equal(started.expiresAt, 61_000);
  assert.equal(guard.shouldConfirmClose().manager, "apt");
  guard.observeInput("\u0003");
  assert.equal(guard.status(), null);

  guard.observeCommand("npm install");
  now = 70_000;
  assert.equal(guard.status(), null);

  const tracker = tools.createCommandLineTracker({ now: () => now });
  assert.equal(tracker.feed("npm insx").type, "buffer");
  tracker.feed("\u007f");
  tracker.feed("tall");
  const submitted = tracker.feed(" dependencies\r");
  assert.equal(submitted.type, "submit");
  assert.equal(submitted.command, "npm install dependencies");
  assert.equal(submitted.guard.manager, "npm");
  assert.equal(tracker.feed("\u0003").type, "cancel");
  assert.equal(tracker.guard.status(), null);
});

test("language detection covers common remote file types", () => {
  const cases = {
    "/srv/app/server.js": "javascript",
    "/srv/app/src/main.ts": "typescript",
    "/etc/app/config.json": "json",
    "/usr/local/bin/deploy.sh": "shell",
    "/opt/scripts/check.py": "python",
    "/srv/app/site.css": "css",
    "/srv/app/index.html": "html",
    "/srv/app/docker-compose.yaml": "yaml",
    "/srv/app/README.md": "markdown",
    "/etc/app/app.ini": "ini",
    "/srv/app/Dockerfile.prod": "dockerfile",
    "/srv/app/Dockerfile": "dockerfile",
    "/srv/app/query.sql": "sql",
    "Makefile": "plain"
  };
  for (const [filePath, expected] of Object.entries(cases)) {
    assert.equal(tools.detectLanguage(filePath), expected, filePath);
  }
  assert.equal(Object.keys(tools.LANGUAGE_LABELS).length >= 10, true);
});

test("syntax highlighter escapes hostile content and preserves source text", () => {
  const js = `const danger = "</span><script>alert(1)</script>"; // <img src=x onerror=alert(1)>\nfunction run(a) { return a + 1; }`;
  const highlighted = tools.highlightCode(js, "javascript");
  assert.equal(highlighted.includes("<script>"), false);
  assert.equal(highlighted.includes("<img"), false);
  assert.match(highlighted, /&lt;script&gt;alert\(1\)&lt;\/script&gt;/);
  assert.match(highlighted, /<span class="te-token te-keyword">const<\/span>/);
  assert.match(highlighted, /te-comment/);
  assert.match(highlighted, /te-function/);
  const plainText = highlighted
    .replace(/<[^>]+>/g, "")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&amp;/g, "&");
  assert.equal(plainText, js);

  const json = tools.highlightCode('{"name":"<x>","ok":true,"count":3}', "json");
  assert.match(json, /te-property/);
  assert.match(json, /te-keyword/);
  assert.match(json, /&lt;x&gt;/);
  assert.equal(tools.highlightCode("<b>plain</b>", "plain"), "&lt;b&gt;plain&lt;/b&gt;");

  const samples = {
    python: 'def build(name: str):\n    return f"hello {name}" # comment',
    shell: '#!/bin/sh\necho "$HOME" # comment\ninstall_app() { echo ok; }',
    css: '.card { color: #fff; width: 12px; }',
    html: '<div class="x"><script>alert(1)</script></div>',
    yaml: "name: demo\nenabled: true\ncount: 3 # note",
    markdown: "# Title\n\n**bold** and `code`\n```js\nconst x = 1;\n```",
    ini: "[section]\nkey=value\nenabled=true",
    dockerfile: "FROM node:22\nRUN npm ci --omit=dev\nENV PORT=3000",
    sql: "SELECT id FROM users WHERE active = true -- filter"
  };
  for (const [language, sample] of Object.entries(samples)) {
    const output = tools.highlightCode(sample, language);
    assert.equal(output.includes("<script>"), false, language);
    assert.ok(output.includes("te-token"), language);
  }
});

test("advanced search supports regex, case, whole words, selections and invalid patterns", () => {
  const text = "const foo = 1;\nconst foobar = 2;\nconst bar = foo;";
  const all = tools.findTextMatchesAdvanced(text, "foo");
  assert.equal(all.ok, true);
  assert.equal(all.matches.length, 3);
  assert.deepEqual(
    [all.matches[0].line, all.matches[0].column],
    [1, 7]
  );
  const whole = tools.findTextMatchesAdvanced(text, "foo", { wholeWord: true });
  assert.equal(whole.matches.length, 2);
  const regex = tools.findTextMatchesAdvanced(text, "const (\\w+) = (\\d+)", {
    regex: true
  });
  assert.equal(regex.matches.length, 2);
  assert.deepEqual(regex.matches[0].groups, ["foo", "1"]);
  const invalid = tools.findTextMatchesAdvanced(text, "(", { regex: true });
  assert.equal(invalid.ok, false);
  assert.match(invalid.error, /正则表达式无效/);
  const tied = tools.findTextMatchesAdvanced("Foo foo FOO", "foo", { matchCase: true });
  assert.equal(tied.matches.length, 1);
  const selectedStart = text.indexOf("const foobar");
  const selectedEnd = text.indexOf("\n", selectedStart);
  const selected = tools.findTextMatchesAdvanced(text, "foo", {
    selectionOnly: true,
    selectionStart: selectedStart,
    selectionEnd: selectedEnd
  });
  assert.equal(selected.matches.length, 1);
  assert.equal(selected.matches[0].line, 2);
  const emptyRegex = tools.findTextMatchesAdvanced(text, "^", { regex: true });
  assert.deepEqual(Array.from(emptyRegex.matches), []);
});

test("advanced replace preserves captures, literal replacement and selection bounds", () => {
  const text = "a1=10\na2=20\na3=30";
  const regex = tools.replaceAllAdvanced(text, "(a\\d)=(\\d+)", "$2:$1", {
    regex: true,
    wholeWord: true
  });
  assert.equal(regex.ok, true);
  assert.equal(regex.count, 3);
  assert.equal(regex.text, "10:a1\n20:a2\n30:a3");
  const literal = tools.replaceAllAdvanced("price $1", "price", "$2", {
    regex: false
  });
  assert.equal(literal.text, "$2 $1");
  const selectionStart = text.indexOf("a2");
  const selectionEnd = text.indexOf("a3");
  const selected = tools.replaceAllAdvanced(text, "a\\d", "x", {
    regex: true,
    selectionOnly: true,
    selectionStart,
    selectionEnd
  });
  assert.equal(selected.count, 1);
  assert.equal(selected.text, "a1=10\nx=20\na3=30");
  const invalid = tools.replaceAllAdvanced(text, "[", "x", { regex: true });
  assert.equal(invalid.ok, false);
  assert.equal(invalid.text, text);
});

test("advanced regex replace matches native numbered capture fallback semantics", () => {
  const cases = [
    ["ab", "(a)", "$12", "a2b"],
    ["ab", "(a)", "$01", "ab"],
    ["ab", "(a)", "$02", "$02b"],
    ["abc", "(a)(b)", "$20", "b0c"],
    ["abc", "(a)(b)", "$0", "$0c"]
  ];
  for (const [text, query, replacement, expected] of cases) {
    const result = tools.replaceAllAdvanced(text, query, replacement, {
      regex: true
    });
    assert.equal(result.ok, true, `${query} ${replacement}`);
    assert.equal(result.text, expected, `${query} ${replacement}`);
  }
});

test("regex safety rejects overlapping alternation quantifiers", () => {
  for (const pattern of ["(a|aa)+$", "(?:foo|foobar)*", "(x|x?)+", "(?:a+)+"]) {
    const result = tools.findTextMatchesAdvanced("aaaa", pattern, {
      regex: true
    });
    assert.equal(result.ok, false, pattern);
    assert.match(result.error, /量词|卡顿/);
    const replaced = tools.replaceAllAdvanced("aaaa", pattern, "x", {
      regex: true
    });
    assert.equal(replaced.ok, false, pattern);
  }
  const overlapping = tools.findTextMatchesAdvanced("aaaa", "(a|aa)+$", {
    regex: true
  });
  assert.match(overlapping.error, /重叠分支量词/);
});

test("newline, BOM and text encoding helpers are stable and idempotent", () => {
  assert.equal(tools.detectNewlineStyle("a\nb\n"), "lf");
  assert.equal(tools.detectNewlineStyle("a\r\nb\r\n"), "crlf");
  assert.equal(tools.detectNewlineStyle("a\nb\r\n"), "mixed");
  assert.equal(tools.detectNewlineStyle("a\rb"), "cr");
  assert.equal(tools.detectNewlineStyle("single line"), "none");
  assert.equal(tools.convertNewlines("a\r\nb\rc\n", "lf"), "a\nb\nc\n");
  assert.equal(tools.convertNewlines("a\r\nb\rc\n", "crlf"), "a\r\nb\r\nc\r\n");
  assert.equal(tools.hasUtf8Bom("\uFEFFhello"), true);
  assert.equal(tools.hasUtf8Bom("hello"), false);
  assert.equal(tools.stripBom("\uFEFFhello"), "hello");
  assert.equal(tools.addUtf8Bom("\uFEFFhello"), "\uFEFFhello");
  const inspected = tools.inspectTextEncoding("\uFEFFa\r\nb");
  assert.equal(inspected.encoding, "utf-8-bom");
  assert.equal(inspected.hasBom, true);
  assert.equal(inspected.newlineStyle, "crlf");
});

test("outline extraction finds Markdown headings and common code symbols", () => {
  const markdown = "# Title\n\n```js\n# ignored heading\n```\n## Section\n### Detail";
  const md = tools.extractOutline(markdown, "markdown");
  assert.deepEqual(
    Array.from(md, (item) => [item.line, item.level, item.label]),
    [
      [1, 1, "Title"],
      [6, 2, "Section"],
      [7, 3, "Detail"]
    ]
  );
  const js = [
    "export async function loadThing() {",
    "}",
    "export class Service {",
    "}",
    "interface Config {",
    "}",
    "const answer = (x) => x + 1;"
  ].join("\n");
  const jsOutline = tools.extractOutline(js, "javascript");
  assert.deepEqual(
    Array.from(jsOutline, (item) => `${item.kind}:${item.label}`),
    ["function:loadThing", "class:Service", "type:Config", "function:answer"]
  );
  const python = "class Worker:\n    async def run(self):\n        pass\ndef helper():\n    pass";
  const pyOutline = tools.extractOutline(python, "python");
  assert.deepEqual(
    Array.from(pyOutline, (item) => `${item.kind}:${item.label}:${item.level}`),
    ["class:Worker:0", "function:run:1", "function:helper:0"]
  );
  assert.deepEqual(
    Array.from(tools.extractOutline("deploy() {\n}\nfunction clean() { :; }", "shell"), (item) => item.label),
    ["deploy", "clean"]
  );
});

test("tool module exposes browser API and stylesheet defines editor and terminal surfaces", () => {
  const source = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal-editor-tools.js"),
    "utf8"
  );
  const css = fs.readFileSync(
    path.join(__dirname, "..", "src", "renderer", "terminal-editor-tools.css"),
    "utf8"
  );
  assert.match(source, /root\.OrbitTerminalEditorTools = api/);
  for (const className of [
    ".te-editor-stage",
    ".te-editor-highlight",
    ".te-token.te-keyword",
    ".te-editor-outline",
    ".te-terminal-drawer",
    ".te-terminal-suggestion-popover",
    ".te-terminal-install-banner",
    ".te-outline-item"
  ]) {
    assert.ok(css.includes(className), className);
  }
});
