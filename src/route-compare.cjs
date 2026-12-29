"use strict";

const MIN_COMPARE_NODES = 2;
const MAX_COMPARE_NODES = 8;
const MAX_COMPARE_ITEMS = 240;

function cleanText(value, maxLength = 160) {
  return String(value ?? "")
    .replace(/[\u0000-\u001f\u007f]/g, "")
    .trim()
    .slice(0, maxLength);
}

function normalizeCompareNodeIds(input) {
  const raw = Array.isArray(input) ? input : [input];
  if (!raw.length) {
    return {
      ok: false,
      error: `请选择 ${MIN_COMPARE_NODES}–${MAX_COMPARE_NODES} 个节点进行对比`
    };
  }
  const ids = [];
  const seen = new Set();
  for (const item of raw) {
    if (typeof item !== "string" && typeof item !== "number") {
      return { ok: false, error: "节点标识无效" };
    }
    const id = String(item).trim();
    if (!id ||
        id.length > 128 ||
        /[\u0000-\u001f\u007f]/.test(id)) {
      return { ok: false, error: "节点标识无效" };
    }
    if (!seen.has(id)) {
      seen.add(id);
      ids.push(id);
    }
  }
  if (ids.length < MIN_COMPARE_NODES || ids.length > MAX_COMPARE_NODES) {
    return {
      ok: false,
      error: `请选择 ${MIN_COMPARE_NODES}–${MAX_COMPARE_NODES} 个节点进行对比`
    };
  }
  return { ok: true, ids };
}

function parseRouteLine(line) {
  const text = cleanText(line, 300);
  if (!text) return null;
  const tokens = text.split(/\s+/);
  const destination = tokens[0] || "";
  if (!destination) return null;
  const valueAfter = (key) => {
    const index = tokens.findIndex((token) => token.toLowerCase() === key);
    return index >= 0 ? tokens[index + 1] || "" : "";
  };
  return {
    destination,
    gateway: valueAfter("via"),
    device: valueAfter("dev"),
    metric: valueAfter("metric")
  };
}

function normalizeRouteForCompare(route) {
  const source = route && typeof route === "object"
    ? route
    : parseRouteLine(route);
  if (!source) {
    return {
      destination: "",
      gateway: "",
      device: "",
      metric: null
    };
  }
  let destination = cleanText(
    source.destination ?? source.dst ?? source.to ?? "",
    160
  ).toLowerCase();
  let gateway = cleanText(
    source.gateway ?? source.via ?? source.nextHop ?? "",
    128
  ).toLowerCase();
  let device = cleanText(
    source.device ?? source.dev ?? source.interface ?? "",
    64
  ).toLowerCase();
  let metricRaw = source.metric;
  if (!destination || !gateway || !device) {
    const parsed = parseRouteLine(source.raw);
    if (parsed) {
      if (!destination) destination = parsed.destination.toLowerCase();
      if (!gateway) gateway = parsed.gateway.toLowerCase();
      if (!device) device = parsed.device.toLowerCase();
      if (metricRaw === undefined || metricRaw === null || metricRaw === "") {
        metricRaw = parsed.metric;
      }
    }
  }
  if (destination === "0.0.0.0/0") destination = "default";
  const metricNumber = Number(metricRaw);
  const metric = metricRaw !== "" &&
    metricRaw !== null &&
    metricRaw !== undefined &&
    Number.isInteger(metricNumber) &&
    metricNumber >= 0 &&
    metricNumber <= 2147483647
    ? metricNumber
    : null;
  return { destination, gateway, device, metric };
}

function routeCompareKey(route) {
  const normalized = normalizeRouteForCompare(route);
  if (!normalized.destination) return "";
  return [
    normalized.destination,
    normalized.gateway,
    normalized.device,
    normalized.metric === null ? "" : String(normalized.metric)
  ].join("|");
}

function normalizeVlanForCompare(vlan) {
  const item = vlan && typeof vlan === "object" ? vlan : {};
  const rawId = Number(item.id ?? item.vlanId);
  const id = Number.isInteger(rawId) && rawId >= 0 && rawId <= 4094
    ? rawId
    : null;
  return {
    id,
    name: cleanText(item.name ?? item.interface ?? "", 64),
    parent: cleanText(item.parent ?? item.device ?? "", 64),
    state: cleanText(item.state ?? item.status ?? "", 24).toLowerCase()
  };
}

function vlanCompareKey(vlan) {
  const normalized = normalizeVlanForCompare(vlan);
  if (normalized.id === null && !normalized.name && !normalized.parent) return "";
  return [
    normalized.id === null ? "" : String(normalized.id),
    normalized.parent,
    normalized.name
  ].join("|");
}

function buildComparisonRows(snapshots, options, kind) {
  const maxItems = Math.max(
    1,
    Math.min(
      500,
      Number.isInteger(options.maxItems)
        ? options.maxItems
        : MAX_COMPARE_ITEMS
    )
  );
  const nodes = [];
  const normalizedSnapshots = [];
  const seenNodes = new Set();
  for (const snapshot of Array.isArray(snapshots) ? snapshots : []) {
    if (!snapshot || typeof snapshot !== "object") continue;
    const nodeId = typeof snapshot.nodeId === "string"
      ? snapshot.nodeId.trim()
      : (typeof snapshot.nodeId === "number" && Number.isFinite(snapshot.nodeId)
        ? String(snapshot.nodeId)
        : "");
    if (!nodeId || nodeId.length > 128 || seenNodes.has(nodeId)) continue;
    seenNodes.add(nodeId);
    const ok = snapshot.ok !== false;
    const normalized = {
      nodeId,
      name: cleanText(snapshot.name || nodeId, 80),
      status: cleanText(snapshot.status || (ok ? "online" : "offline"), 24),
      ok,
      backend: cleanText(snapshot.backend || "unsupported", 40),
      error: ok ? "" : cleanText(snapshot.error || "节点数据不可用", 300),
      routeCount: 0,
      vlanCount: 0,
      snapshot
    };
    nodes.push(normalized);
    normalizedSnapshots.push(normalized);
  }
  const activeIds = nodes.filter((node) => node.ok).map((node) => node.nodeId);
  const activeSet = new Set(activeIds);
  const comparable = activeIds.length >= 2;
  const itemMap = new Map();
  normalizedSnapshots.forEach((node) => {
    const snapshot = node.snapshot;
    if (!snapshot || !node.ok) return;
    const rawItems = kind === "routes"
      ? (Array.isArray(snapshot.routes) ? snapshot.routes : [])
      : (Array.isArray(snapshot.vlans) ? snapshot.vlans : []);
    const deduped = new Set();
    for (const raw of rawItems) {
      const normalized = kind === "routes"
        ? normalizeRouteForCompare(raw)
        : normalizeVlanForCompare(raw);
      const key = kind === "routes"
        ? routeCompareKey(normalized)
        : vlanCompareKey(normalized);
      if (!key || deduped.has(key)) continue;
      deduped.add(key);
      let entry = itemMap.get(key);
      if (!entry) {
        entry = {
          key,
          ...normalized,
          presentNodeIds: new Set()
        };
        itemMap.set(key, entry);
      }
      entry.presentNodeIds.add(node.nodeId);
    }
    if (kind === "routes") {
      node.routeCount = deduped.size;
    } else {
      node.vlanCount = deduped.size;
    }
  });
  const rows = [];
  let differentCount = 0;
  let commonCount = 0;
  let missingCount = 0;
  for (const entry of itemMap.values()) {
    const presentCount = activeIds.filter((id) => entry.presentNodeIds.has(id)).length;
    let rowKind;
    if (!comparable) {
      rowKind = "single";
    } else if (presentCount === activeIds.length) {
      rowKind = "common";
      commonCount += 1;
    } else {
      rowKind = "different";
      differentCount += 1;
      missingCount += activeIds.length - presentCount;
    }
    const presence = {};
    for (const node of nodes) {
      presence[node.nodeId] = node.ok
        ? entry.presentNodeIds.has(node.nodeId)
        : null;
    }
    const { presentNodeIds, ...fields } = entry;
    rows.push({
      ...fields,
      kind: rowKind,
      presentCount,
      missingCount: comparable ? activeIds.length - presentCount : 0,
      presence
    });
  }
  const kindOrder = { different: 0, single: 1, common: 2 };
  rows.sort((left, right) => {
    const order = kindOrder[left.kind] - kindOrder[right.kind];
    if (order !== 0) return order;
    if (left.kind === "different" && left.missingCount !== right.missingCount) {
      return right.missingCount - left.missingCount;
    }
    const leftLabel = kind === "routes"
      ? `${left.destination} ${left.gateway} ${left.device}`
      : `${left.id ?? ""} ${left.parent} ${left.name}`;
    const rightLabel = kind === "routes"
      ? `${right.destination} ${right.gateway} ${right.device}`
      : `${right.id ?? ""} ${right.parent} ${right.name}`;
    return leftLabel.localeCompare(rightLabel);
  });
  const total = rows.length;
  const truncated = total > maxItems;
  const publicNodes = nodes.map(({ snapshot, ...node }) => node);
  return {
    nodes: publicNodes,
    activeCount: activeIds.length,
    comparable,
    section: {
      rows: truncated ? rows.slice(0, maxItems) : rows,
      common: commonCount,
      different: differentCount,
      missing: missingCount,
      total,
      truncated
    }
  };
}

function buildRouteComparison(snapshots, options = {}) {
  const routeResult = buildComparisonRows(snapshots, options, "routes");
  const vlanResult = buildComparisonRows(snapshots, options, "vlans");
  const nodes = routeResult.nodes.map((node) => {
    const vlanNode = vlanResult.nodes.find((item) => item.nodeId === node.nodeId);
    return {
      ...node,
      vlanCount: vlanNode ? vlanNode.vlanCount : 0
    };
  });
  return {
    ok: true,
    version: 1,
    generatedAt: Date.now(),
    nodes,
    activeCount: routeResult.activeCount,
    comparable: routeResult.comparable,
    routes: routeResult.section,
    vlans: vlanResult.section,
    truncated: routeResult.section.truncated || vlanResult.section.truncated
  };
}

function formatRouteCompareSummary(result) {
  if (!result || typeof result !== "object") return "";
  const nodes = Array.isArray(result.nodes) ? result.nodes : [];
  const lines = [
    `OrbitDesk 路由对比 · ${nodes.length} 个节点 · 可用 ${Number(result.activeCount) || 0} 个`
  ];
  for (const node of nodes) {
    lines.push(
      `- ${node.name || node.nodeId}: ${node.ok ? "可用" : `不可用（${node.error || "读取失败"}）`}` +
      (node.ok ? ` · 路由 ${node.routeCount} · VLAN ${node.vlanCount}` : "")
    );
  }
  const routes = result.routes || {};
  const vlans = result.vlans || {};
  lines.push(
    `路由：共同 ${routes.common || 0} · 差异 ${routes.different || 0} · 缺失 ${routes.missing || 0}`,
    `VLAN：共同 ${vlans.common || 0} · 差异 ${vlans.different || 0} · 缺失 ${vlans.missing || 0}`
  );
  return lines.join("\n");
}

function comparisonSummary(result) {
  const routes = result?.routes && typeof result.routes === "object"
    ? result.routes
    : {};
  const vlans = result?.vlans && typeof result.vlans === "object"
    ? result.vlans
    : {};
  return {
    activeCount: Math.max(0, Number(result?.activeCount) || 0),
    comparable: result?.comparable === true,
    truncated: result?.truncated === true,
    routes: {
      common: Math.max(0, Number(routes.common) || 0),
      different: Math.max(0, Number(routes.different) || 0),
      missing: Math.max(0, Number(routes.missing) || 0),
      total: Math.max(0, Number(routes.total) || 0),
      truncated: routes.truncated === true
    },
    vlans: {
      common: Math.max(0, Number(vlans.common) || 0),
      different: Math.max(0, Number(vlans.different) || 0),
      missing: Math.max(0, Number(vlans.missing) || 0),
      total: Math.max(0, Number(vlans.total) || 0),
      truncated: vlans.truncated === true
    }
  };
}

function comparisonKeySets(result) {
  const routeRows = Array.isArray(result?.routes?.rows) ? result.routes.rows : [];
  const vlanRows = Array.isArray(result?.vlans?.rows) ? result.vlans.rows : [];
  return {
    routeKeys: [...new Set(routeRows
      .map((row) => String(row?.key || "").trim())
      .filter(Boolean))],
    vlanKeys: [...new Set(vlanRows
      .map((row) => String(row?.key || "").trim())
      .filter(Boolean))],
    truncated: Boolean(
      result?.truncated ||
      result?.routes?.truncated ||
      result?.vlans?.truncated
    )
  };
}

function compareComparisonKeys(previous, current) {
  const previousRoutes = new Set(
    Array.isArray(previous?.routeKeys) ? previous.routeKeys : []
  );
  const currentRoutes = new Set(
    Array.isArray(current?.routeKeys) ? current.routeKeys : []
  );
  const previousVlans = new Set(
    Array.isArray(previous?.vlanKeys) ? previous.vlanKeys : []
  );
  const currentVlans = new Set(
    Array.isArray(current?.vlanKeys) ? current.vlanKeys : []
  );
  const addedRoutes = [...currentRoutes].filter((key) => !previousRoutes.has(key)).length;
  const removedRoutes = [...previousRoutes].filter((key) => !currentRoutes.has(key)).length;
  const addedVlans = [...currentVlans].filter((key) => !previousVlans.has(key)).length;
  const removedVlans = [...previousVlans].filter((key) => !currentVlans.has(key)).length;
  return {
    addedRoutes,
    removedRoutes,
    addedVlans,
    removedVlans,
    changed: addedRoutes + removedRoutes + addedVlans + removedVlans > 0
  };
}

module.exports = {
  MIN_COMPARE_NODES,
  MAX_COMPARE_NODES,
  MAX_COMPARE_ITEMS,
  normalizeCompareNodeIds,
  normalizeRouteForCompare,
  routeCompareKey,
  normalizeVlanForCompare,
  vlanCompareKey,
  buildRouteComparison,
  formatRouteCompareSummary,
  comparisonSummary,
  comparisonKeySets,
  compareComparisonKeys
};
