const https = require("node:https");
const net = require("node:net");

const cache = new Map();
const pending = new Map();
const MAX_RESPONSE_BYTES = 64 * 1024;
const LOOKUP_TIMEOUT_MS = 4500;

function isPrivateIp(address) {
  const host = String(address || "").trim().replace(/^\[|\]$/g, "");
  const version = net.isIP(host);
  if (version === 4) {
    const [a, b] = host.split(".").map(Number);
    return a === 0 || a === 10 || a === 127 || a >= 224 ||
      (a === 100 && b >= 64 && b <= 127) ||
      (a === 169 && b === 254) ||
      (a === 172 && b >= 16 && b <= 31) ||
      (a === 192 && b === 168);
  }
  if (version === 6) {
    const lower = host.toLowerCase();
    return lower === "::" || lower === "::1" ||
      lower.startsWith("fc") || lower.startsWith("fd") ||
      lower.startsWith("fe80:");
  }
  return false;
}

function lookupIpLocation(address, options = {}) {
  const ip = String(address || "").trim().replace(/^\[|\]$/g, "");
  if (!net.isIP(ip)) {
    return Promise.resolve({ ok: false, ip, label: "", private: false });
  }
  if (isPrivateIp(ip)) {
    return Promise.resolve({
      ok: true,
      ip,
      label: "本地 / 内网",
      private: true
    });
  }
  if (cache.has(ip)) return Promise.resolve(cache.get(ip));
  if (pending.has(ip)) return pending.get(ip);
  if (typeof options.get === "function") {
    return Promise.resolve(options.get(ip));
  }
  const task = new Promise((resolve) => {
    let settled = false;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      pending.delete(ip);
      if (value?.ok) cache.set(ip, value);
      resolve(value);
    };
    const request = https.get(
      `https://ipwho.is/${encodeURIComponent(ip)}?lang=zh-CN`,
      { timeout: LOOKUP_TIMEOUT_MS },
      (response) => {
        const chunks = [];
        let total = 0;
        response.on("data", (chunk) => {
          total += chunk.length;
          if (total > MAX_RESPONSE_BYTES) {
            request.destroy();
            finish({ ok: false, ip, label: "" });
            return;
          }
          chunks.push(chunk);
        });
        response.on("end", () => {
          if (settled) return;
          try {
            const data = JSON.parse(Buffer.concat(chunks).toString("utf8"));
            const parts = [data.country, data.region, data.city]
              .map((part) => String(part || "").trim())
              .filter(Boolean);
            finish({
              ok: data.success !== false && parts.length > 0,
              ip,
              label: parts.join(" "),
              country: String(data.country || ""),
              region: String(data.region || ""),
              city: String(data.city || "")
            });
          } catch {
            finish({ ok: false, ip, label: "" });
          }
        });
        response.on("error", () => finish({ ok: false, ip, label: "" }));
      }
    );
    request.on("timeout", () => {
      request.destroy();
      finish({ ok: false, ip, label: "" });
    });
    request.on("error", () => finish({ ok: false, ip, label: "" }));
  });
  pending.set(ip, task);
  return task;
}

module.exports = { lookupIpLocation, isPrivateIp };
