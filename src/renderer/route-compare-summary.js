(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  if (root && typeof root === "object") root.OrbitRouteCompareSummary = api;
})(typeof window !== "undefined" ? window : globalThis, function () {
  "use strict";

  function formatRouteCompareSummary(result, options = {}) {
    if (!result || typeof result !== "object") return "";
    const nodes = Array.isArray(result.nodes) ? result.nodes : [];
    const formatDate = typeof options.formatDate === "function"
      ? options.formatDate
      : (value) => {
          const timestamp = Number(value);
          return Number.isFinite(timestamp) && timestamp > 0
            ? new Date(timestamp).toISOString()
            : "—";
        };
    const lines = [
      `OrbitDesk 路由对比 · ${nodes.length} 个节点 · 可用 ${Number(result.activeCount) || 0} 个`
    ];
    for (const node of nodes) {
      lines.push(
        `- ${node.name || node.nodeId}: ${node.ok ? "可用" : `不可用（${node.error || "读取失败"}）`}` +
        (node.ok
          ? ` · 路由 ${Number(node.routeCount) || 0} · VLAN ${Number(node.vlanCount) || 0}`
          : "")
      );
    }
    const routes = result.routes || {};
    const vlans = result.vlans || {};
    lines.push(
      `路由：共同 ${routes.common || 0} · 差异 ${routes.different || 0} · 缺失 ${routes.missing || 0}`,
      `VLAN：共同 ${vlans.common || 0} · 差异 ${vlans.different || 0} · 缺失 ${vlans.missing || 0}`
    );
    const trend = result.trend && typeof result.trend === "object"
      ? result.trend
      : null;
    if (trend?.hasPrevious && trend.changed) {
      lines.push(
        `较上次快照（${formatDate(trend.previousAt)}）：` +
        `路由 +${Number(trend.addedRoutes) || 0} / -${Number(trend.removedRoutes) || 0} · ` +
        `VLAN +${Number(trend.addedVlans) || 0} / -${Number(trend.removedVlans) || 0}`
      );
    }
    return lines.join("\n");
  }

  return { formatRouteCompareSummary };
});
