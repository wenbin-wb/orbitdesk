const assert = require("node:assert/strict");
const test = require("node:test");
const {
  statusLabel,
  statusDetail,
  statusTone,
  progressPercent,
  summarizeSessions,
  renderQueueItem,
  renderQueuePanel,
  renderAppDialog,
  renderWriteBackConfirm
} = require("../src/renderer/external-edit-queue-view.js");

const icon = (name) => `<svg data-icon="${name}"></svg>`;
const t = (_zh, en) => en || _zh;

function session(patch = {}) {
  return {
    id: "q1",
    machineId: "m1",
    remotePath: "/srv/report.docx",
    name: "report.docx",
    appName: "WPS Office",
    status: "ready",
    progress: 100,
    changed: false,
    size: 1024,
    sessionId: "ext_1",
    localPath: "/cache/report.docx",
    error: "",
    checkError: "",
    retryable: false,
    ...patch
  };
}

test("queue item renders state, progress, safe paths and contextual actions", () => {
  const changed = session({
    status: "changed",
    changed: true,
    name: "<img src=x onerror=alert(1)>",
    remotePath: "/srv/<script>.docx",
    sha256: "hash-changed"
  });
  const html = renderQueueItem(changed, { t, icon });
  assert.match(html, /is-changed/);
  assert.match(html, /data-tf-action="external-writeback-one"/);
  assert.match(html, /data-tf-action="external-check"/);
  assert.match(html, /data-tf-action="external-reveal"/);
  assert.match(html, /data-tf-action="external-dismiss"/);
  assert.match(html, /&lt;img src=x onerror=alert\(1\)&gt;/);
  assert.match(html, /&lt;script&gt;\.docx/);
  assert.doesNotMatch(html, /<script>|<img /);

  const busy = renderQueueItem(session({
    status: "uploading",
    progress: 57,
    changed: true
  }), { t, icon });
  assert.match(busy, /role="progressbar"/);
  assert.match(busy, /aria-valuenow="57"/);
  assert.match(busy, /style="width:57%"/);
  assert.match(busy, /data-tf-action="external-dismiss"[^>]*disabled/);
  assert.doesNotMatch(busy, /data-tf-action="external-writeback-one"/);

  const retry = renderQueueItem(session({
    status: "error",
    sessionId: "",
    retryable: true,
    error: "<b>open failed</b>"
  }), { t, icon });
  assert.match(retry, /data-tf-action="external-retry-open"/);
  assert.match(retry, /&lt;b&gt;open failed&lt;\/b&gt;/);

  const failedWrite = renderQueueItem(session({
    status: "error",
    changed: true,
    error: "remote conflict"
  }), { t, icon });
  assert.match(failedWrite, /data-tf-action="external-writeback-one"/);
  assert.match(failedWrite, /Retry write-back/);
  assert.match(failedWrite, /data-tf-action="external-check"/);
});

test("queue panel summarizes batch status and enables batch actions correctly", () => {
  const sessions = [
    session({ id: "a", status: "ready", sessionId: "ext_a" }),
    session({ id: "b", status: "changed", changed: true, sessionId: "ext_b" }),
    session({ id: "c", status: "saved", sessionId: "ext_c" }),
    session({ id: "d", status: "error", sessionId: "", retryable: true })
  ];
  assert.deepEqual(summarizeSessions(sessions), {
    total: 4,
    waiting: 0,
    changed: 1,
    saved: 1,
    failed: 1
  });
  const html = renderQueuePanel({
    sessions,
    collapsed: false,
    t,
    icon
  });
  assert.match(html, /Local edit queue/);
  assert.match(html, /4 files/);
  assert.match(html, /1 modified/);
  assert.match(html, /1 saved/);
  assert.match(html, /1 failed/);
  assert.match(html, /data-tf-action="external-check-all"/);
  assert.match(html, /data-tf-action="external-writeback-changed"/);
  assert.doesNotMatch(html, /data-tf-action="external-writeback-changed"[^>]*disabled/);
  assert.equal((html.match(/role="listitem"/g) || []).length, 4);

  const collapsed = renderQueuePanel({
    sessions,
    collapsed: true,
    t,
    icon
  });
  assert.match(collapsed, /aria-expanded="false"/);
  assert.doesNotMatch(collapsed, /role="listitem"/);

  const waiting = renderQueuePanel({
    sessions: [session({ id: "x", status: "downloading", progress: 18, changed: true })],
    t,
    icon
  });
  assert.match(waiting, /1 busy/);
  assert.match(waiting, /data-tf-action="external-writeback-changed"[^>]*disabled/);
  assert.equal(renderQueuePanel({ sessions: [] }), "");
});

test("status helpers cover every queue stage and clamp progress", () => {
  for (const status of [
    "queued",
    "preparing",
    "downloading",
    "opening",
    "checking",
    "changed",
    "saving",
    "uploading",
    "committing",
    "saved",
    "error",
    "ready"
  ]) {
    const item = session({ status, error: status === "error" ? "boom" : "" });
    assert.equal(typeof statusLabel(item, t), "string");
    assert.equal(typeof statusDetail(item, t), "string");
    assert.ok(statusLabel(item, t).length > 0);
    assert.ok(statusDetail(item, t).length > 0);
    assert.ok(statusTone(item).startsWith("is-"));
  }
  assert.equal(progressPercent({ progress: -10 }), 0);
  assert.equal(progressPercent({ progress: 140 }), 100);
  assert.equal(progressPercent({ progress: "38.6" }), 39);
  assert.equal(statusTone({ status: "ready", changed: true }), "is-changed");
});

test("upload progress and resumable errors expose byte counts and recovery guidance", () => {
  const uploading = renderQueueItem(session({
    status: "uploading",
    progress: 40,
    uploadId: "up_0123456789abcdef01234567",
    uploadedBytes: 5,
    totalBytes: 13,
    uploadResumable: true
  }), { t, icon });
  assert.match(uploading, /5 B \/ 13 B/);
  assert.match(uploading, /38%/);
  assert.match(uploading, /aria-valuenow="38"/);
  assert.match(uploading, /style="width:38%"/);
  assert.doesNotMatch(uploading, /tfiles-ext-progress is-resumable/);

  const resumable = renderQueueItem(session({
    status: "error",
    changed: true,
    progress: 40,
    error: "network interrupted",
    uploadId: "up_0123456789abcdef01234567",
    uploadedBytes: 5,
    totalBytes: 13,
    uploadResumable: true
  }), { t, icon });
  assert.match(resumable, /data-tf-action="external-writeback-one"/);
  assert.match(resumable, /Retry write-back/);
  assert.match(resumable, /tfiles-ext-progress is-resumable/);
  assert.match(resumable, /aria-valuenow="38"/);
  assert.match(resumable, /resume from 38%/i);
  assert.match(resumable, /5 B \/ 13 B/);
  assert.match(resumable, /network interrupted/);

  const empty = renderQueueItem(session({
    status: "error",
    changed: true,
    error: "finish failed",
    uploadId: "up_0123456789abcdef01234567",
    uploadedBytes: 0,
    totalBytes: 0,
    uploadResumable: true
  }), { t, icon });
  assert.match(empty, /Upload is prepared and can be resumed/);
  assert.match(empty, /data-tf-action="external-writeback-one"/);
});

test("app dialog recommends apps for the file type and supports batch summaries", () => {
  const apps = [
    { id: "wps", name: "WPS Office", executable: "/Applications/wpsoffice.app/Contents/MacOS/wpsoffice" },
    { id: "chrome", name: "Google Chrome", executable: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" }
  ];
  const single = renderAppDialog({
    entries: [{ name: "report.docx", path: "/srv/report.docx" }],
    apps,
    selected: "wps",
    selectedIndex: 1,
    t,
    icon
  });
  assert.match(single, /Open with a local app/);
  assert.match(single, /report\.docx/);
  assert.match(single, /WPS Office/);
  assert.match(single, /Recommended/);
  assert.match(single, /data-tf-external-app="wps"[^>]*aria-selected="true"/);
  assert.doesNotMatch(single, /Google Chrome[\s\S]*Recommended/);

  const batch = renderAppDialog({
    entries: Array.from({ length: 7 }, (_, index) => ({
      name: `page-${index + 1}.html`,
      path: `/srv/page-${index + 1}.html`
    })),
    apps,
    selected: "chrome",
    selectedIndex: 2,
    loading: true,
    error: "<bad request>",
    t,
    icon
  });
  assert.match(batch, /Open 7 files locally/);
  assert.match(batch, /\+2/);
  assert.match(batch, /Google Chrome/);
  assert.match(batch, /Recommended/);
  assert.match(batch, /&lt;bad request&gt;/);
  assert.match(batch, /disabled>Working/);
  assert.doesNotMatch(batch, /<bad request>/);
});

test("batch write-back confirmation lists targets and escapes hostile content", () => {
  const html = renderWriteBackConfirm({
    sessions: [
      session({
        id: "a",
        name: "<b>report</b>.docx",
        remotePath: "/srv/<script>.docx",
        size: 2048
      }),
      session({
        id: "b",
        name: "notes.txt",
        remotePath: "/srv/notes.txt",
        appName: "TextEdit",
        size: 0
      })
    ],
    t,
    icon
  });
  assert.match(html, /Write back 2 remote files/);
  assert.match(html, /&lt;b&gt;report&lt;\/b&gt;\.docx/);
  assert.match(html, /&lt;script&gt;\.docx/);
  assert.match(html, /notes\.txt/);
  assert.match(html, /TextEdit/);
  assert.match(html, /2\.0 KB/);
  assert.match(html, /data-tf-action="external-writeback-confirm"/);
  assert.doesNotMatch(html, /<script>|<b>report/);
  const empty = renderWriteBackConfirm({ sessions: [], t, icon });
  assert.match(empty, /data-tf-action="external-writeback-confirm"[^>]*disabled/);
});
