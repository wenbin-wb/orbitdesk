const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { createLocalService } = require("../src/local-service.cjs");

let token = "";

async function post(port, route, body = {}) {
  const response = await fetch(`http://127.0.0.1:${port}${route}`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(token ? { "X-Orbit-Token": token } : {})
    },
    body: JSON.stringify(body)
  });
  return response.json();
}

test("local service exposes archive, URL download, packaged download and properties routes", async () => {
  const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "orbitdesk-file-advanced-"));
  const calls = [];
  const fakeSsh = {
    async createRemoteArchive(machine, paths, destination, options) {
      calls.push({ method: "archive", machine, paths, destination, options });
      return { ok: true, archivePath: destination, format: options.format, entries: paths.length };
    },
    async extractRemoteArchive(machine, archive, destination, options) {
      calls.push({ method: "extract", machine, archive, destination, options });
      return { ok: true, archivePath: archive, destination, extractedEntries: 3 };
    },
    async downloadUrlToRemote(machine, url, directory, fileName, options) {
      calls.push({ method: "url", machine, url, directory, fileName, options });
      return { ok: true, url, directory, fileName, remotePath: `${directory}/${fileName}`, bytes: 12 };
    },
    async downloadRemoteArchive(machine, paths, localPath, options) {
      calls.push({ method: "downloadArchive", machine, paths, localPath, options });
      return { ok: true, localPath, bytes: 99, cleanupOk: true };
    },
    async getRemoteFileProperties(machine, remotePath) {
      calls.push({ method: "properties", machine, remotePath });
      return { ok: true, path: remotePath, type: "file", size: 12, mode: "0644" };
    },
    async searchRemoteFiles(machine, rootPath, query, options) {
      calls.push({ method: "search", machine, rootPath, query, options });
      return {
        ok: true,
        root: rootPath,
        query,
        entries: [{
          name: "report.txt",
          path: `${rootPath}/report.txt`,
          type: "file",
          size: 12
        }],
        count: 1,
        limited: false
      };
    }
  };
  const service = createLocalService({ dataDir: dataDirectory, sshBackend: fakeSsh });
  const ports = await service.start(0);
  token = ports.accessToken;
  try {
    const added = await post(ports.multiPort, "/node/add", {
      name: "Files Node",
      ip: "192.0.2.50",
      port: 22,
      userName: "root",
      authType: "password",
      authValue: "secret"
    });
    const id = added.data.id;

    const archive = await post(ports.multiPort, "/node/files/archive", {
      id,
      paths: ["/srv/a", "/srv/b"],
      destination: "/srv/a.zip",
      format: "zip"
    });
    assert.equal(archive.data.ok, true);
    assert.equal(archive.data.format, "zip");
    assert.deepEqual(calls[0].paths, ["/srv/a", "/srv/b"]);
    assert.equal(calls[0].options.format, "zip");

    const extract = await post(ports.multiPort, "/node/files/extract", {
      id,
      path: "/srv/a.zip",
      destination: "/srv/a"
    });
    assert.equal(extract.data.extractedEntries, 3);
    assert.equal(calls[1].archive, "/srv/a.zip");

    const url = await post(ports.multiPort, "/node/files/downloadUrl", {
      id,
      url: "https://example.com/file.bin",
      directory: "/srv",
      fileName: "renamed.bin"
    });
    assert.equal(url.data.fileName, "renamed.bin");
    assert.equal(calls[2].directory, "/srv");

    const packed = await post(ports.multiPort, "/node/files/downloadArchive", {
      id,
      paths: ["/srv/reports"],
      localPath: "/tmp/reports.tar.gz"
    });
    assert.equal(packed.data.cleanupOk, true);
    assert.equal(calls[3].localPath, "/tmp/reports.tar.gz");

    const properties = await post(ports.multiPort, "/node/files/properties", {
      id,
      path: "/srv/file.txt"
    });
    assert.equal(properties.data.mode, "0644");
    assert.equal(calls[4].remotePath, "/srv/file.txt");

    const search = await post(ports.multiPort, "/node/files/search", {
      id,
      path: "/srv/app",
      query: "report",
      maxResults: 50,
      maxDepth: 4
    });
    assert.equal(search.data.ok, true);
    assert.equal(search.data.entries[0].path, "/srv/app/report.txt");
    assert.equal(calls[5].rootPath, "/srv/app");
    assert.equal(calls[5].query, "report");
    assert.equal(calls[5].options.maxResults, 50);
    assert.equal(calls[5].options.maxDepth, 4);
  } finally {
    await ports.close();
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  }
});
