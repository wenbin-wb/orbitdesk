const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const test = require("node:test");
const {
  compareVersions,
  normalizeVersion,
  checkForUpdates
} = require("../src/update-check.cjs");

function fakeResponse(statusCode, body) {
  return (url, options, callback) => {
    const request = new EventEmitter();
    request.setTimeout = () => {};
    request.destroy = (error) => {
      request.emit("error", error || new Error("destroyed"));
    };
    queueMicrotask(() => {
      const response = new EventEmitter();
      response.statusCode = statusCode;
      response.headers = {};
      response.setEncoding = () => {};
      response.resume = () => {};
      callback(response);
      queueMicrotask(() => {
        if (body !== undefined) {
          response.emit("data", typeof body === "string" ? body : JSON.stringify(body));
        }
        response.emit("end");
      });
    });
    return request;
  };
}

test("semantic version comparison orders releases and prereleases", () => {
  assert.deepEqual(normalizeVersion("v1.2.3-rc.1"), {
    major: 1,
    minor: 2,
    patch: 3,
    prerelease: "rc.1"
  });
  assert.equal(normalizeVersion("invalid"), null);
  assert.ok(compareVersions("1.0.0", "1.0.0-dev.0") > 0);
  assert.ok(compareVersions("1.0.1", "1.0.0") > 0);
  assert.ok(compareVersions("1.1.0", "1.0.9") > 0);
  assert.ok(compareVersions("2.0.0", "1.9.9") > 0);
  assert.equal(compareVersions("1.0.0", "v1.0.0"), 0);
});

test("update check reports newer stable releases and tolerates failures", async () => {
  const newer = await checkForUpdates({
    currentVersion: "1.0.0",
    get: fakeResponse(200, {
      tag_name: "v1.1.0",
      name: "OrbitDesk 1.1.0",
      html_url: "https://github.com/wenbin-wb/orbitdesk/releases/tag/v1.1.0",
      published_at: "2026-01-01T00:00:00Z",
      prerelease: false,
      body: "Release notes"
    })
  });
  assert.equal(newer.ok, true);
  assert.equal(newer.hasUpdate, true);
  assert.equal(newer.latestVersion, "1.1.0");
  assert.match(newer.htmlUrl, /releases\/tag\/v1\.1\.0$/);

  const current = await checkForUpdates({
    currentVersion: "1.1.0",
    get: fakeResponse(200, { tag_name: "v1.1.0", prerelease: false })
  });
  assert.equal(current.ok, true);
  assert.equal(current.hasUpdate, false);

  const prerelease = await checkForUpdates({
    currentVersion: "1.0.0",
    get: fakeResponse(200, { tag_name: "v2.0.0-beta.1", prerelease: true })
  });
  assert.equal(prerelease.ok, true);
  assert.equal(prerelease.hasUpdate, false);

  const missing = await checkForUpdates({
    currentVersion: "1.0.0",
    get: fakeResponse(404, { message: "Not Found" })
  });
  assert.equal(missing.ok, true);
  assert.equal(missing.hasUpdate, false);

  const failed = await checkForUpdates({
    currentVersion: "1.0.0",
    get: fakeResponse(500, { message: "boom" })
  });
  assert.equal(failed.ok, false);
  assert.equal(failed.code, "UPDATE_CHECK_FAILED");
});
