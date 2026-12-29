(function () {
  "use strict";

  try {
    const consume = window.__orbitdeskConsumeLegacyStorage;
    const legacy = typeof consume === "function" ? consume() : null;
    if (!legacy || typeof legacy !== "object" || Array.isArray(legacy)) return;
    if (window.localStorage.length > 0) return;
    for (const [key, value] of Object.entries(legacy)) {
      if (typeof key !== "string" || !key.startsWith("orbitdesk:")) continue;
      if (typeof value !== "string" || value.length > 4_500_000) continue;
      try {
        window.localStorage.setItem(key, value);
      } catch {}
    }
  } catch {}
})();
