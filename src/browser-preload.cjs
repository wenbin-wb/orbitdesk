const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("orbitBrowserShell", {
  platform: process.platform,
  minimize: () => ipcRenderer.send("orbit:browser-window", "minimize"),
  toggleMaximize: () => ipcRenderer.send("orbit:browser-window", "toggle-maximize"),
  close: () => ipcRenderer.send("orbit:browser-window", "close"),
  externalInfo: () => ipcRenderer.invoke("orbit:browser-shell-external-info"),
  openExternal: (url) => ipcRenderer.invoke("orbit:browser-shell-open-external", { url }),
  onTunnelState: (callback) => {
    if (typeof callback !== "function") return () => {};
    const listener = (_event, state) => callback(state);
    ipcRenderer.on("orbit:browser-tunnel-state", listener);
    return () => ipcRenderer.removeListener("orbit:browser-tunnel-state", listener);
  }
});
