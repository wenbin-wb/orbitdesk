const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const root = path.join(__dirname, "..");
const read = (relativePath) => fs.readFileSync(path.join(root, relativePath), "utf8");

test("main process backup IPC stays behind dialogs, trustedSender and service lifecycle", () => {
  const main = read("src/main.cjs");
  const manager = read("src/backup-manager.cjs");
  assert.match(main, /require\("\.\/backup-manager\.cjs"\)/);
  assert.match(main, /ipcMain\.handle\("orbit:backup-export"/);
  assert.match(main, /ipcMain\.handle\("orbit:backup-import"/);
  assert.match(main, /ipcMain\.handle\("orbit:backup-snapshots-list"/);
  assert.match(main, /ipcMain\.handle\("orbit:backup-snapshots-export"/);
  assert.match(main, /ipcMain\.handle\("orbit:backup-snapshots-delete"/);
  assert.match(main, /ipcMain\.handle\("orbit:backup-snapshots-restore"/);
  assert.match(main, /ipcMain\.handle\("orbit:backup-snapshots-policy-get"/);
  assert.match(main, /ipcMain\.handle\("orbit:backup-snapshots-policy-set"/);
  assert.match(main, /ipcMain\.handle\("orbit:backup-snapshots-prune"/);
  assert.match(main, /ipcMain\.handle\("orbit:notification-show"/);
  assert.match(main, /Notification\.isSupported/);
  assert.match(main, /restoreWorkspaceFromDecrypted\(/);
  assert.match(main, /dialog\.showSaveDialog\(mainWindow/);
  assert.match(main, /dialog\.showOpenDialog\(mainWindow/);
  assert.match(main, /runServiceLifecycle\(async \(\) =>/);
  assert.match(main, /await stopServiceInternal\(\)/);
  assert.match(main, /await startServiceInternal\(port\)/);
  assert.match(main, /createSafetyBackup\(/);
  assert.match(main, /readSafetyBackupMetadata\(/);
  assert.match(main, /exportSafetyBackup\(/);
  assert.match(main, /calculateBackupStorageUsage\(/);
  assert.match(main, /evaluateBackupCapacity\(/);
  assert.match(main, /backupCapacitySummary\(/);
  assert.match(main, /pruneSafetyBackups\(/);
  assert.match(main, /backup-policy\.json/);
  assert.match(main, /readBackupPolicy\(/);
  assert.match(main, /writeBackupPolicy\(/);
  assert.match(main, /capacityBytes:\s*DEFAULT_BACKUP_CAPACITY_BYTES/);
  assert.match(main, /capacityCount:\s*DEFAULT_BACKUP_CAPACITY_COUNT/);
  assert.match(main, /normalizeBackupCapacityBytes\(/);
  assert.match(main, /normalizeBackupCapacityCount\(/);
  assert.match(main, /applyWorkspaceFiles\(/);
  assert.match(main, /backupDirectory\(\)/);
  assert.match(main, /service:\s*serviceStatus\(\)/);
  assert.match(manager, /BACKUP_FORMAT = "orbitdesk-encrypted-backup"/);
  assert.match(manager, /aes-256-gcm/);
  assert.match(manager, /scryptSync/);
  assert.match(manager, /BACKUP_DESTINATION_UNSAFE/);
  assert.match(manager, /BACKUP_AUTH_FAILED/);
  assert.match(manager, /ALLOWED_WORKSPACE_FILES/);
  assert.match(manager, /pruneSafetyBackups/);
  assert.match(manager, /INVALID_BACKUP_RETENTION/);
  assert.match(manager, /exportSafetyBackup/);
  assert.match(manager, /sha256/);
  assert.match(manager, /atomicWriteFileExclusive/);
  assert.match(manager, /calculateBackupStorageUsage/);
  assert.match(manager, /INVALID_BACKUP_CAPACITY_THRESHOLD/);

  const snapshotExportHandler = main.slice(
    main.indexOf('ipcMain.handle("orbit:backup-snapshots-export"'),
    main.indexOf('ipcMain.handle("orbit:backup-snapshots-delete"')
  );
  assert.match(snapshotExportHandler, /readSafetyBackupMetadata\(backupDirectory\(\), payload\?\.id\)/);
  assert.match(snapshotExportHandler, /dialog\.showSaveDialog\(mainWindow/);
  assert.match(snapshotExportHandler, /dataDir:\s*serviceDataDirectory\(\)/);
  assert.doesNotMatch(snapshotExportHandler, /payload\?\.(?:filePath|destination|path)/);
  assert.doesNotMatch(snapshotExportHandler, /password/);
  const policySetHandler = main.slice(
    main.indexOf('ipcMain.handle("orbit:backup-snapshots-policy-set"'),
    main.indexOf('ipcMain.handle("orbit:backup-snapshots-prune"')
  );
  assert.match(policySetHandler, /capacityBytes:\s*payload\?\.capacityBytes/);
  assert.match(policySetHandler, /capacityCount:\s*payload\?\.capacityCount/);
  assert.match(policySetHandler, /capacity:\s*backupCapacitySummary\(policy\)/);
});

test("preload and renderer API expose only fixed encrypted backup methods", () => {
  const preload = read("src/preload.cjs");
  const api = read("src/renderer/api.js");
  assert.match(preload, /backups:\s*\{/);
  assert.match(preload, /export:\s*\(payload\) => ipcRenderer\.invoke\("orbit:backup-export"/);
  assert.match(preload, /import:\s*\(payload\) => ipcRenderer\.invoke\("orbit:backup-import"/);
  assert.match(preload, /listSnapshots:\s*\(\) => ipcRenderer\.invoke\("orbit:backup-snapshots-list"/);
  assert.match(preload, /exportSnapshot:\s*\(payload\) => ipcRenderer\.invoke\("orbit:backup-snapshots-export"/);
  assert.match(preload, /deleteSnapshot:\s*\(payload\) => ipcRenderer\.invoke\("orbit:backup-snapshots-delete"/);
  assert.match(preload, /restoreSnapshot:\s*\(payload\) => ipcRenderer\.invoke\("orbit:backup-snapshots-restore"/);
  assert.match(preload, /getPolicy:\s*\(\) => ipcRenderer\.invoke\("orbit:backup-snapshots-policy-get"/);
  assert.match(preload, /setPolicy:\s*\(payload\) => ipcRenderer\.invoke\("orbit:backup-snapshots-policy-set"/);
  assert.match(preload, /capacityBytes:\s*payload\?\.capacityBytes/);
  assert.match(preload, /capacityCount:\s*payload\?\.capacityCount/);
  assert.match(preload, /pruneSnapshots:\s*\(payload\) => ipcRenderer\.invoke\("orbit:backup-snapshots-prune"/);
  assert.match(preload, /notifications:\s*\{/);
  assert.match(preload, /ipcRenderer\.invoke\("orbit:notification-show"/);
  assert.match(preload, /password:\s*payload\?\.password/);
  assert.doesNotMatch(preload, /backup-export.*filePath/);
  const snapshotExportBridge = preload.slice(
    preload.indexOf("exportSnapshot:"),
    preload.indexOf("deleteSnapshot:")
  );
  assert.match(snapshotExportBridge, /id:\s*payload\?\.id/);
  assert.doesNotMatch(snapshotExportBridge, /filePath|destination|password/);
  assert.match(api, /async function exportEncryptedBackup\(password\)/);
  assert.match(api, /async function importEncryptedBackup\(password\)/);
  assert.match(api, /bridge\.backups\.export\(\{ password/);
  assert.match(api, /bridge\.backups\.import\(\{ password/);
  assert.match(api, /exportEncryptedBackup,/);
  assert.match(api, /importEncryptedBackup,/);
});

test("settings backup UI collects passphrases safely and refreshes after restore", () => {
  const app = read("src/renderer/app.js");
  const styles = read("src/renderer/styles.css");
  assert.match(app, /id="backup-settings"/);
  assert.match(app, /data-action="open-backup-export"/);
  assert.match(app, /data-action="open-backup-import"/);
  assert.match(app, /data-action="refresh-backup-snapshots"/);
  assert.match(app, /data-action="export-backup-snapshot"/);
  assert.match(app, /data-action="restore-backup-snapshot"/);
  assert.match(app, /data-action="delete-backup-snapshot"/);
  assert.match(app, /data-action="save-backup-policy"/);
  assert.match(app, /data-action="prune-backup-snapshots"/);
  assert.match(app, /data-backup-policy-retention/);
  assert.match(app, /data-backup-capacity-mb/);
  assert.match(app, /data-backup-capacity-count/);
  assert.match(app, /data-backup-capacity/);
  assert.match(app, /data-form="backup-snapshot-restore"/);
  assert.match(app, /bridge\.restoreSnapshot\(\{ id: snapshotId, password \}\)/);
  assert.match(app, /bridge\.exportSnapshot\(\{ id \}\)/);
  assert.match(app, /bridge\.deleteSnapshot\(\{ id \}\)/);
  assert.match(app, /bridge\.getPolicy\(\)/);
  assert.match(app, /policyValues = readBackupPolicyInputs\(\)/);
  assert.match(app, /bridge\.setPolicy\(policyValues\)/);
  assert.match(app, /bridge\.pruneSnapshots\(\{ retentionCount \}\)/);
  assert.match(app, /renderBackupSnapshots\(\)/);
  assert.match(app, /renderBackupPolicy\(\)/);
  assert.match(app, /renderBackupCapacity\(\)/);
  assert.match(app, /function readBackupPolicyInputs\(\)/);
  assert.match(app, /function normalizeBackupCapacityBytes\(/);
  assert.match(app, /function normalizeBackupCapacityCount\(/);
  assert.match(app, /exportingId/);
  assert.match(app, /store\.exportError/);
  assert.match(app, /store\.exportResult/);
  assert.match(app, /backup-export-feedback/);
  assert.match(app, /SHA-256/);
  assert.match(app, /不会自动删除/);
  assert.match(app, /data-form="backup-export"/);
  assert.match(app, /data-form="backup-import"/);
  assert.match(app, /name="password" minlength="8" maxlength="128"/);
  assert.match(app, /name="confirm"/);
  assert.match(app, /name="confirmOverwrite" required/);
  assert.match(app, /Api\.exportEncryptedBackup\(password\)/);
  assert.match(app, /Api\.importEncryptedBackup\(password\)/);
  assert.match(app, /async function reloadWorkspaceAfterBackupRestore/);
  assert.match(app, /安全快照/);
  assert.match(app, /备份口令与仓库密码相互独立/);
  assert.match(app, /支持 TXT、Markdown、PDF、DOCX、HTML/);
  assert.match(app, /backups\//);
  assert.match(styles, /\.backup-grid\s*\{/);
  assert.match(styles, /\.backup-panel\s*\{/);
  assert.match(styles, /\.backup-confirm-check\s*\{/);
  assert.match(styles, /\.backup-policy-row\s*\{/);
  assert.match(styles, /\.backup-policy-actions\s*\{/);
  assert.match(styles, /\.backup-capacity\s*\{/);
  assert.match(styles, /\.backup-capacity-alert\s*\{/);
  assert.match(styles, /\.backup-policy-controls\s*\{/);
  assert.match(styles, /\.backup-policy-input\s*\{/);
  assert.match(styles, /\.backup-export-feedback\s*\{/);

  const snapshotExportAction = app.slice(
    app.indexOf('if (action === "export-backup-snapshot")'),
    app.indexOf('if (action === "save-backup-policy")')
  );
  assert.match(snapshotExportAction, /if \(!id \|\| store\.exportingId\) return/);
  assert.match(snapshotExportAction, /bridge\.exportSnapshot\(\{ id \}\)/);
  assert.match(snapshotExportAction, /store\.exportingId = id/);
  assert.match(snapshotExportAction, /result\?\.canceled/);
  assert.match(snapshotExportAction, /result\?\.ok/);
  assert.doesNotMatch(snapshotExportAction, /password/);
});
