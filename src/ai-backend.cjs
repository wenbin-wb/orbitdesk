const dns = require("node:dns").promises;
const crypto = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const https = require("node:https");
const net = require("node:net");
const path = require("node:path");
const zlib = require("node:zlib");
const { extractPdfText } = require("./pdf-text-extractor.cjs");
const { shellSingleQuote } = require("./shared/shell.cjs");
const { redactSecretsInText } = require("./shared/redact.cjs");
const {
  crc32Buffer,
  findEndOfCentralDirectory,
  normalizeZipName
} = require("./shared/zip-utils.cjs");

const AGENT_TOOL_POLICY_LABELS = Object.freeze({
  ask: "始终询问",
  auto: "静默执行",
  excluded: "禁止执行"
});
const AGENT_TOOL_CATALOG = Object.freeze([
  {
    key: "system_info",
    label: "系统信息",
    description: "汇总已授权主机的系统、内核、CPU、内存、磁盘和运行时间信息",
    requiresMachine: true,
    supported: true,
    risk: "low",
    parameters: {
      type: "object",
      properties: {},
      additionalProperties: false
    }
  },
  {
    key: "process_list",
    label: "进程查询",
    description: "使用固定 ps 命令读取活动进程并按关键词在服务端过滤和截断",
    requiresMachine: true,
    supported: true,
    risk: "low",
    parameters: {
      type: "object",
      properties: {
        filter: { type: "string", maxLength: 256 }
      },
      additionalProperties: false
    }
  },
  {
    key: "file_read",
    label: "文件读取",
    description: "读取已授权主机上的文本或二进制文件，最多读取 512 KiB",
    requiresMachine: true,
    supported: true,
    risk: "medium",
    parameters: {
      type: "object",
      properties: {
        path: { type: "string", minLength: 1, maxLength: 4096 },
        max_bytes: { type: "integer", minimum: 1, maximum: 524288 }
      },
      required: ["path"],
      additionalProperties: false
    }
  },
  {
    key: "file_write",
    label: "文件写入",
    description: "在已授权主机写入或覆盖文件，单次内容上限 524288 字符",
    requiresMachine: true,
    supported: true,
    risk: "high",
    parameters: {
      type: "object",
      properties: {
        path: { type: "string", minLength: 1, maxLength: 4096 },
        content: { type: "string", maxLength: 524288 }
      },
      required: ["path", "content"],
      additionalProperties: false
    }
  },
  {
    key: "terminal_execute",
    label: "终端命令执行",
    description: "在已授权主机执行非交互命令，带硬超时与输出上限",
    requiresMachine: true,
    supported: true,
    risk: "high",
    parameters: {
      type: "object",
      properties: {
        command: { type: "string", minLength: 1, maxLength: 16384 },
        timeout_seconds: { type: "integer", minimum: 1, maximum: 120 }
      },
      required: ["command"],
      additionalProperties: false
    }
  },
  {
    key: "network_diagnose",
    label: "网络诊断",
    description: "对目标主机执行 DNS、Ping 和 TCP 连通性诊断",
    requiresMachine: true,
    supported: true,
    risk: "medium",
    parameters: {
      type: "object",
      properties: {
        host: { type: "string", minLength: 1, maxLength: 253 },
        port: { type: "integer", minimum: 1, maximum: 65535 }
      },
      required: ["host"],
      additionalProperties: false
    }
  },
  {
    key: "service_manage",
    label: "服务查询",
    description: "只读查询 systemd 服务或 Docker 容器状态，不执行变更操作",
    requiresMachine: true,
    supported: true,
    risk: "low",
    parameters: {
      type: "object",
      properties: {
        scope: {
          type: "string",
          enum: ["all", "services", "docker"]
        }
      },
      additionalProperties: false
    }
  },
  {
    key: "log_search",
    label: "日志检索",
    description: "使用固定命令读取系统或登录日志并返回截断后的关键行",
    requiresMachine: true,
    supported: true,
    risk: "low",
    parameters: {
      type: "object",
      properties: {
        scope: {
          type: "string",
          enum: ["system", "login"]
        }
      },
      additionalProperties: false
    }
  },
  {
    key: "knowledge_search",
    label: "知识库检索",
    description: "在本地知识库中检索相关内容，无需选择远程节点",
    requiresMachine: false,
    supported: true,
    risk: "low",
    parameters: {
      type: "object",
      properties: {
        query: { type: "string", minLength: 1, maxLength: 2048 },
        limit: { type: "integer", minimum: 1, maximum: 8 }
      },
      required: ["query"],
      additionalProperties: false
    }
  },
  {
    key: "command_history",
    label: "命令历史",
    description: "检索本地已保存命令的名称、内容和标签，无需选择远程节点",
    requiresMachine: false,
    supported: true,
    risk: "low",
    parameters: {
      type: "object",
      properties: {
        query: { type: "string", maxLength: 256 },
        limit: { type: "integer", minimum: 1, maximum: 20 }
      },
      additionalProperties: false
    }
  },
  {
    key: "skill_execute",
    label: "技能执行",
    description: "本地技能执行能力暂未开放",
    requiresMachine: false,
    supported: false,
    risk: "high",
    parameters: null
  }
]);
const AGENT_TOOL_MAP = new Map(
  AGENT_TOOL_CATALOG.map((definition) => [definition.key, definition])
);
const CUSTOM_TOOL_LIMIT = 30;
const CUSTOM_TOOL_PARAMETER_LIMIT = 8;
const CUSTOM_TOOL_TEMPLATE_MAX_CHARS = 2000;
const CUSTOM_TOOL_NAME_MAX_CHARS = 60;
const CUSTOM_TOOL_DESCRIPTION_MAX_CHARS = 400;
const CUSTOM_TOOL_PARAMETER_TYPES = Object.freeze([
  "string",
  "integer",
  "number",
  "boolean",
  "enum"
]);
const CUSTOM_TOOL_ID_PATTERN = /^custom_tool_[A-Za-z0-9_-]{8,64}$/;
const CUSTOM_TOOL_NAME_PATTERN = /^custom_[a-z][a-z0-9_]{0,47}$/;
const CUSTOM_TOOL_PARAMETER_PATTERN = /^[A-Za-z_][A-Za-z0-9_]{0,31}$/;
const CUSTOM_TOOL_CONTROL_PATTERN = /[\u0000-\u001f\u007f]/;
const CUSTOM_TOOL_TEMPLATE_CONTROL_PATTERN = /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/;
const CUSTOM_TOOL_PLACEHOLDER_PATTERN = /\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g;

function normalizeToolPolicy(value, fallback = "ask") {
  if (value === undefined || value === null) return fallback;
  const text = String(value).trim().toLowerCase();
  if (!text) return fallback;
  if (["0", "ask", "always_ask", "always-ask", "confirm", "manual"].includes(text)) {
    return "ask";
  }
  if (["1", "auto", "silent", "silent_run", "silent-run"].includes(text)) {
    return "auto";
  }
  if ([
    "2",
    "excluded",
    "exclude",
    "disabled",
    "disable",
    "prohibit",
    "prohibited",
    "blocked",
    "block",
    "forbidden",
    "off"
  ].includes(text)) {
    return "excluded";
  }
  return fallback;
}

function toolPolicyLabel(policy) {
  return AGENT_TOOL_POLICY_LABELS[normalizeToolPolicy(policy, "ask")] ||
    AGENT_TOOL_POLICY_LABELS.ask;
}

function agentToolDefinition(key) {
  return AGENT_TOOL_MAP.get(String(key || "").trim()) || null;
}

function buildAgentToolSchema(key) {
  const definition = agentToolDefinition(key);
  if (!definition || !definition.supported) return null;
  return {
    type: "function",
    function: {
      name: definition.key,
      description: definition.description,
      parameters: JSON.parse(JSON.stringify(definition.parameters))
    }
  };
}

function customToolError(code, message) {
  return createError(code, message);
}

function normalizeCustomToolText(value, label, maxChars, options = {}) {
  const raw = String(value ?? "").trim();
  if (!raw) {
    if (options.required === false) return "";
    throw customToolError("CUSTOM_TOOL_INVALID", `${label}不能为空`);
  }
  if (raw.length > maxChars) {
    throw customToolError("CUSTOM_TOOL_INVALID", `${label}不能超过 ${maxChars} 个字符`);
  }
  const controlPattern = options.multiline
    ? CUSTOM_TOOL_TEMPLATE_CONTROL_PATTERN
    : CUSTOM_TOOL_CONTROL_PATTERN;
  if (controlPattern.test(raw)) {
    throw customToolError("CUSTOM_TOOL_INVALID", `${label}包含非法控制字符`);
  }
  return raw;
}

function normalizeCustomToolEnumValues(value) {
  if (!Array.isArray(value) || !value.length || value.length > 30) {
    throw customToolError("CUSTOM_TOOL_INVALID", "枚举参数必须提供 1–30 个选项");
  }
  const result = [];
  const seen = new Set();
  for (const raw of value) {
    const item = String(raw ?? "").trim();
    if (!item || item.length > 80 || CUSTOM_TOOL_CONTROL_PATTERN.test(item)) {
      throw customToolError("CUSTOM_TOOL_INVALID", "枚举选项无效或超过 80 个字符");
    }
    if (seen.has(item)) continue;
    seen.add(item);
    result.push(item);
  }
  if (!result.length) {
    throw customToolError("CUSTOM_TOOL_INVALID", "枚举参数至少需要一个有效选项");
  }
  return result.slice(0, 30);
}

function normalizeCustomToolParameter(raw, index) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw customToolError("CUSTOM_TOOL_INVALID", `第 ${index + 1} 个参数格式无效`);
  }
  const name = String(raw.name ?? "").trim();
  if (!CUSTOM_TOOL_PARAMETER_PATTERN.test(name)) {
    throw customToolError(
      "CUSTOM_TOOL_INVALID",
      `第 ${index + 1} 个参数名必须匹配字母/数字/下划线规则`
    );
  }
  const type = String(raw.type ?? "").trim().toLowerCase();
  if (!CUSTOM_TOOL_PARAMETER_TYPES.includes(type)) {
    throw customToolError("CUSTOM_TOOL_INVALID", `参数 ${name} 的类型不受支持`);
  }
  if (raw.required !== undefined && typeof raw.required !== "boolean") {
    throw customToolError("CUSTOM_TOOL_INVALID", `参数 ${name} 的必填标记必须是布尔值`);
  }
  const description = raw.description === undefined || raw.description === null
    ? ""
    : normalizeCustomToolText(raw.description, `参数 ${name} 说明`, 200, {
        required: false
      });
  const enumValues = type === "enum"
    ? normalizeCustomToolEnumValues(raw.enumValues ?? raw.enum_values)
    : [];
  return {
    name,
    type,
    description,
    required: raw.required === true,
    enumValues
  };
}

function normalizeCustomToolName(value) {
  let name = String(value ?? "").trim().toLowerCase();
  if (!name) {
    throw customToolError("CUSTOM_TOOL_INVALID", "工具函数名不能为空");
  }
  if (!name.startsWith("custom_")) name = `custom_${name}`;
  if (!CUSTOM_TOOL_NAME_PATTERN.test(name)) {
    throw customToolError(
      "CUSTOM_TOOL_INVALID",
      "工具函数名必须以 custom_ 开头，仅含小写字母、数字和下划线且不超过 55 个字符"
    );
  }
  if (AGENT_TOOL_MAP.has(name)) {
    throw customToolError("CUSTOM_TOOL_INVALID", "工具函数名不能与内置工具冲突");
  }
  return name;
}

function customToolPolicy(definition) {
  return definition?.enabled === false ? "excluded" : "ask";
}

function normalizeCustomToolDefinition(input, options = {}) {
  if (!input || typeof input !== "object" || Array.isArray(input)) {
    throw customToolError("CUSTOM_TOOL_INVALID", "自定义工具定义格式无效");
  }
  const existing = options.existing && typeof options.existing === "object"
    ? options.existing
    : null;
  let id = existing?.id ? String(existing.id) : "";
  if (id) {
    if (!CUSTOM_TOOL_ID_PATTERN.test(id)) {
      throw customToolError("CUSTOM_TOOL_INVALID", "自定义工具标识无效");
    }
  } else if (options.generateId === true) {
    id = `custom_tool_${crypto.randomUUID()}`;
  } else {
    throw customToolError("CUSTOM_TOOL_INVALID", "缺少自定义工具标识");
  }
  const name = normalizeCustomToolText(
    input.name ?? existing?.name,
    "工具显示名称",
    CUSTOM_TOOL_NAME_MAX_CHARS
  );
  const toolName = normalizeCustomToolName(
    input.toolName ?? input.tool_name ?? input.key ?? existing?.toolName
  );
  const description = normalizeCustomToolText(
    input.description ?? existing?.description,
    "工具说明",
    CUSTOM_TOOL_DESCRIPTION_MAX_CHARS
  );
  const rawParameters = input.parameters !== undefined
    ? input.parameters
    : existing?.parameters ?? [];
  if (!Array.isArray(rawParameters)) {
    throw customToolError("CUSTOM_TOOL_INVALID", "工具参数必须是数组");
  }
  if (rawParameters.length > CUSTOM_TOOL_PARAMETER_LIMIT) {
    throw customToolError(
      "CUSTOM_TOOL_INVALID",
      `自定义工具最多支持 ${CUSTOM_TOOL_PARAMETER_LIMIT} 个参数`
    );
  }
  const parameters = [];
  const parameterNames = new Set();
  for (let index = 0; index < rawParameters.length; index += 1) {
    const parameter = normalizeCustomToolParameter(rawParameters[index], index);
    if (parameterNames.has(parameter.name)) {
      throw customToolError("CUSTOM_TOOL_INVALID", `参数名重复: ${parameter.name}`);
    }
    parameterNames.add(parameter.name);
    parameters.push(parameter);
  }
  const rawTemplate = input.commandTemplate ??
    input.command_template ??
    input.template ??
    existing?.commandTemplate ??
    "";
  let commandTemplate = String(rawTemplate).replace(/\r\n?/g, "\n").trim();
  if (!commandTemplate) {
    throw customToolError("CUSTOM_TOOL_INVALID", "命令模板不能为空");
  }
  if (commandTemplate.length > CUSTOM_TOOL_TEMPLATE_MAX_CHARS) {
    throw customToolError(
      "CUSTOM_TOOL_INVALID",
      `命令模板不能超过 ${CUSTOM_TOOL_TEMPLATE_MAX_CHARS} 个字符`
    );
  }
  if (CUSTOM_TOOL_TEMPLATE_CONTROL_PATTERN.test(commandTemplate)) {
    throw customToolError("CUSTOM_TOOL_INVALID", "命令模板包含非法控制字符");
  }
  const referenced = new Set();
  const stripped = commandTemplate.replace(
    CUSTOM_TOOL_PLACEHOLDER_PATTERN,
    (_match, placeholder) => {
      if (!parameterNames.has(placeholder)) {
        throw customToolError(
          "CUSTOM_TOOL_INVALID",
          `命令模板引用了未定义参数: ${placeholder}`
        );
      }
      referenced.add(placeholder);
      return "";
    }
  );
  if (stripped.includes("{{") || stripped.includes("}}")) {
    throw customToolError("CUSTOM_TOOL_INVALID", "命令模板包含未闭合或无效的占位符");
  }
  for (const parameter of parameters) {
    if (referenced.has(parameter.name)) parameter.required = true;
  }
  let enabled = existing ? existing.enabled !== false : true;
  if (input.enabled !== undefined) {
    if (typeof input.enabled !== "boolean") {
      throw customToolError("CUSTOM_TOOL_INVALID", "启用状态必须是布尔值");
    }
    enabled = input.enabled;
  }
  if (input.policy !== undefined && input.policy !== null && input.policy !== "") {
    const requestedPolicy = normalizeToolPolicy(input.policy, "ask");
    if (requestedPolicy === "auto") {
      throw customToolError(
        "CUSTOM_TOOL_POLICY_FORBIDDEN",
        "自定义工具必须逐次人工批准，不能配置自动执行"
      );
    }
    if (requestedPolicy === "excluded") enabled = false;
  }
  const existingTools = Array.isArray(options.existingTools)
    ? options.existingTools
    : [];
  if (existingTools.some((tool) =>
    tool &&
    tool.id !== id &&
    String(tool.toolName || "") === toolName
  )) {
    throw customToolError("CUSTOM_TOOL_DUPLICATE", `工具函数名已存在: ${toolName}`);
  }
  const now = options.now || new Date().toISOString();
  const updatedAt = options.preserveUpdatedAt && existing?.updatedAt
    ? existing.updatedAt
    : now;
  return {
    id,
    name,
    toolName,
    description,
    commandTemplate,
    parameters,
    enabled,
    policy: "ask",
    risk: "high",
    createdAt: existing?.createdAt || now,
    updatedAt
  };
}

function normalizeCustomToolCatalog(input, options = {}) {
  const list = Array.isArray(input) ? input.slice(0, CUSTOM_TOOL_LIMIT) : [];
  const result = [];
  const ids = new Set();
  const names = new Set();
  for (const raw of list) {
    if (!raw || typeof raw !== "object" || !CUSTOM_TOOL_ID_PATTERN.test(String(raw.id || ""))) {
      continue;
    }
    if (ids.has(String(raw.id))) continue;
    try {
      const normalized = normalizeCustomToolDefinition(raw, {
        existing: raw,
        existingTools: result,
        now: options.now || new Date().toISOString(),
        preserveUpdatedAt: true
      });
      if (names.has(normalized.toolName)) continue;
      ids.add(normalized.id);
      names.add(normalized.toolName);
      result.push(normalized);
    } catch {}
  }
  return result;
}

function buildCustomToolSchema(definition) {
  if (!definition || definition.enabled === false) return null;
  const properties = {};
  const required = [];
  for (const parameter of Array.isArray(definition.parameters)
    ? definition.parameters
    : []) {
    let schema;
    if (parameter.type === "integer") {
      schema = {
        type: "integer",
        minimum: -2147483648,
        maximum: 2147483647
      };
    } else if (parameter.type === "number") {
      schema = {
        type: "number",
        minimum: -1_000_000_000_000,
        maximum: 1_000_000_000_000
      };
    } else if (parameter.type === "boolean") {
      schema = { type: "boolean" };
    } else if (parameter.type === "enum") {
      schema = { type: "string", enum: [...parameter.enumValues] };
    } else {
      schema = { type: "string", maxLength: 1024 };
    }
    if (parameter.description) schema.description = parameter.description;
    properties[parameter.name] = schema;
    if (parameter.required) required.push(parameter.name);
  }
  return {
    type: "function",
    function: {
      name: definition.toolName,
      description: `[自定义工具] ${definition.description}`,
      parameters: {
        type: "object",
        properties,
        required,
        additionalProperties: false
      }
    }
  };
}

function validateCustomToolArguments(definition, rawArguments) {
  if (!rawArguments || typeof rawArguments !== "object" ||
      Array.isArray(rawArguments) ||
      Object.getPrototypeOf(rawArguments) !== Object.prototype) {
    throw customToolError("CUSTOM_TOOL_INVALID_ARGUMENTS", "arguments 必须是 JSON 纯对象");
  }
  const parameters = Array.isArray(definition?.parameters)
    ? definition.parameters
    : [];
  const known = new Map(parameters.map((parameter) => [parameter.name, parameter]));
  for (const key of Object.keys(rawArguments)) {
    if (!known.has(key)) {
      throw customToolError(
        "CUSTOM_TOOL_INVALID_ARGUMENTS",
        `不允许的参数字段: ${key}`
      );
    }
  }
  const normalized = {};
  for (const parameter of parameters) {
    const hasValue = Object.prototype.hasOwnProperty.call(rawArguments, parameter.name) &&
      rawArguments[parameter.name] !== undefined;
    if (!hasValue) {
      if (parameter.required) {
        throw customToolError(
          "CUSTOM_TOOL_INVALID_ARGUMENTS",
          `缺少必填参数: ${parameter.name}`
        );
      }
      continue;
    }
    const value = rawArguments[parameter.name];
    if (parameter.type === "string" || parameter.type === "enum") {
      if (typeof value !== "string") {
        throw customToolError(
          "CUSTOM_TOOL_INVALID_ARGUMENTS",
          `参数 ${parameter.name} 必须是字符串`
        );
      }
      if (value.length > 1024 || CUSTOM_TOOL_CONTROL_PATTERN.test(value)) {
        throw customToolError(
          "CUSTOM_TOOL_INVALID_ARGUMENTS",
          `参数 ${parameter.name} 超长或包含控制字符`
        );
      }
      if (parameter.type === "enum" && !parameter.enumValues.includes(value)) {
        throw customToolError(
          "CUSTOM_TOOL_INVALID_ARGUMENTS",
          `参数 ${parameter.name} 不在枚举范围内`
        );
      }
      normalized[parameter.name] = value;
      continue;
    }
    if (parameter.type === "integer") {
      if (typeof value !== "number" || !Number.isInteger(value) ||
          value < -2147483648 || value > 2147483647) {
        throw customToolError(
          "CUSTOM_TOOL_INVALID_ARGUMENTS",
          `参数 ${parameter.name} 必须是 32 位整数`
        );
      }
      normalized[parameter.name] = value;
      continue;
    }
    if (parameter.type === "number") {
      if (typeof value !== "number" || !Number.isFinite(value) ||
          Math.abs(value) > 1_000_000_000_000) {
        throw customToolError(
          "CUSTOM_TOOL_INVALID_ARGUMENTS",
          `参数 ${parameter.name} 必须是有限数值`
        );
      }
      normalized[parameter.name] = value;
      continue;
    }
    if (parameter.type === "boolean") {
      if (typeof value !== "boolean") {
        throw customToolError(
          "CUSTOM_TOOL_INVALID_ARGUMENTS",
          `参数 ${parameter.name} 必须是布尔值`
        );
      }
      normalized[parameter.name] = value;
      continue;
    }
    throw customToolError(
      "CUSTOM_TOOL_INVALID_ARGUMENTS",
      `参数 ${parameter.name} 的类型不受支持`
    );
  }
  return normalized;
}

function shellQuoteCustomValue(value) {
  return shellSingleQuote(value);
}

function renderCustomToolCommand(definition, rawArguments) {
  const args = validateCustomToolArguments(definition, rawArguments);
  const parameters = new Map(
    (Array.isArray(definition?.parameters) ? definition.parameters : [])
      .map((parameter) => [parameter.name, parameter])
  );
  const command = String(definition?.commandTemplate || "").replace(
    CUSTOM_TOOL_PLACEHOLDER_PATTERN,
    (_match, name) => {
      const parameter = parameters.get(name);
      if (!parameter) {
        throw customToolError(
          "CUSTOM_TOOL_INVALID",
          `命令模板引用了未定义参数: ${name}`
        );
      }
      const value = args[name];
      if (value === undefined) {
        throw customToolError(
          "CUSTOM_TOOL_INVALID_ARGUMENTS",
          `缺少模板参数: ${name}`
        );
      }
      if (parameter.type === "string" || parameter.type === "enum") {
        return shellQuoteCustomValue(value);
      }
      if (parameter.type === "boolean") return value ? "true" : "false";
      if (parameter.type === "integer" || parameter.type === "number") {
        const text = String(value);
        if (!/^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?$/.test(text)) {
          throw customToolError(
            "CUSTOM_TOOL_INVALID_ARGUMENTS",
            `参数 ${name} 的数值格式无效`
          );
        }
        return text;
      }
      throw customToolError(
        "CUSTOM_TOOL_INVALID_ARGUMENTS",
        `参数 ${name} 的类型不受支持`
      );
    }
  );
  return { command, arguments: args };
}

function normalizeToolPolicyMap(policiesInput) {
  const result = {};
  const add = (key, raw) => {
    const name = String(key || "").trim();
    if (!name) return;
    result[name] = normalizeToolPolicy(raw, "ask");
  };
  const visit = (source) => {
    if (!source) return;
    if (Array.isArray(source)) {
      for (const item of source) {
        if (!item || typeof item !== "object") continue;
        const key = item.key ?? item.tool_key ?? item.toolKey;
        if (!key) continue;
        add(key, item.policy !== undefined ? item.policy : item.value);
      }
      return;
    }
    if (typeof source !== "object") return;
    if (Array.isArray(source.items)) {
      visit(source.items);
      return;
    }
    for (const [key, value] of Object.entries(source)) {
      if (value && typeof value === "object") {
        add(key, value.policy !== undefined ? value.policy : value.value);
      } else {
        add(key, value);
      }
    }
  };
  visit(policiesInput);
  return result;
}

function decorateToolCalls(toolCallsInput, policiesInput, customToolsInput) {
  const toolCalls = Array.isArray(toolCallsInput) ? toolCallsInput : [];
  const policyMap = normalizeToolPolicyMap(policiesInput);
  const customTools = Array.isArray(customToolsInput)
    ? customToolsInput
    : Array.isArray(customToolsInput?.customTools)
      ? customToolsInput.customTools
      : [];
  const customMap = new Map(
    customTools
      .filter((tool) => tool && typeof tool.toolName === "string")
      .map((tool) => [tool.toolName, tool])
  );
  return toolCalls.map((call) => {
    const source = call && typeof call === "object" ? call : {};
    const sourceFunction = source.function && typeof source.function === "object"
      ? source.function
      : null;
    const key = String(sourceFunction?.name || source.name || "").trim();
    const definition = agentToolDefinition(key);
    const customDefinition = customMap.get(key) || null;
    let policy;
    let supported;
    let requiresMachine;
    let risk;
    let commandPreview = "";
    let custom = false;
    let argumentsValid = true;
    let argumentsError = "";
    if (customDefinition) {
      custom = true;
      const mappedPolicy = normalizeToolPolicy(policyMap[key], "ask");
      policy = customDefinition.enabled === false || mappedPolicy === "excluded"
        ? "excluded"
        : "ask";
      supported = true;
      requiresMachine = true;
      risk = "high";
      if (policy !== "excluded") {
        try {
          const rawArguments = sourceFunction?.arguments ?? source.arguments ?? "{}";
          const parsedArguments = typeof rawArguments === "string"
            ? JSON.parse(rawArguments || "{}")
            : rawArguments;
          commandPreview = renderCustomToolCommand(
            customDefinition,
            parsedArguments
          ).command.slice(0, 1200);
        } catch (error) {
          argumentsValid = false;
          argumentsError = error instanceof Error ? error.message : String(error);
        }
      }
    } else {
      policy = definition
        ? normalizeToolPolicy(policyMap[key] ?? "ask", "ask")
        : "excluded";
      supported = Boolean(definition?.supported);
      requiresMachine = Boolean(definition?.requiresMachine);
      risk = definition?.risk || "high";
    }
    const decorated = {
      ...source,
      id: source.id ?? "",
      type: source.type || "function",
      policy,
      policyLabel: toolPolicyLabel(policy),
      supported,
      requiresMachine,
      risk,
      ...(custom ? {
        custom: true,
        commandPreview,
        argumentsValid,
        argumentsError,
        customToolId: customDefinition.id,
        approvalRequired: policy !== "excluded"
      } : {})
    };
    if (sourceFunction) decorated.function = { ...sourceFunction };
    return decorated;
  });
}

const DEFAULT_TIMEOUT_MS = 15_000;
const DEFAULT_MAX_KNOWLEDGE_BYTES = 1_048_576;
const DEFAULT_MAX_RESPONSE_BYTES = 16 * 1_048_576;
const MAX_TOOL_CALLS = 64;
const SUPPORTED_KNOWLEDGE_EXTENSIONS = new Set([
  ".txt",
  ".md",
  ".markdown",
  ".json",
  ".yaml",
  ".yml",
  ".log",
  ".conf",
  ".ini",
  ".html",
  ".htm",
  ".xhtml",
  ".sh",
  ".js",
  ".ts",
  ".css",
  ".csv"
]);
const UNSUPPORTED_BINARY_EXTENSIONS = new Set([
  ".doc",
  ".xls",
  ".xlsx",
  ".ppt",
  ".pptx",
  ".zip",
  ".tar",
  ".gz",
  ".tgz",
  ".rar",
  ".7z",
  ".png",
  ".jpg",
  ".jpeg",
  ".gif",
  ".webp",
  ".ico",
  ".bmp",
  ".mp3",
  ".mp4",
  ".mov",
  ".avi",
  ".wav",
  ".woff",
  ".woff2",
  ".ttf",
  ".otf",
  ".wasm",
  ".exe",
  ".dll",
  ".so",
  ".dylib",
  ".bin",
  ".dat"
]);
const SUPPORTED_REMOTE_CONTENT_TYPES = [
  "application/json",
  "application/x-ndjson",
  "application/pdf",
  "application/yaml",
  "application/x-yaml",
  "application/xhtml+xml",
  "text/plain",
  "text/markdown",
  "text/x-markdown",
  "text/html",
  "text/yaml",
  "text/x-yaml",
  "text/csv"
];
const DOCX_MAX_UNCOMPRESSED_BYTES = 8 * 1_048_576;
const PDF_MAX_STREAM_BYTES = 8 * 1_048_576;
const PDF_MAX_TOTAL_DECOMPRESSED_BYTES = 16 * 1_048_576;
const PDF_MAX_TEXT_CHARS = 2_000_000;
const HTML_BLOCK_TAGS = new Set([
  "address",
  "article",
  "aside",
  "blockquote",
  "br",
  "dd",
  "details",
  "div",
  "dl",
  "dt",
  "figcaption",
  "figure",
  "footer",
  "form",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "header",
  "hr",
  "li",
  "main",
  "nav",
  "ol",
  "p",
  "pre",
  "section",
  "summary",
  "table",
  "tbody",
  "tfoot",
  "thead",
  "ul"
]);
const HTML_IGNORED_TAGS = new Set([
  "script",
  "style",
  "template",
  "noscript",
  "svg",
  "canvas",
  "head"
]);
const HTML_VOID_TAGS = new Set([
  "area",
  "base",
  "br",
  "col",
  "embed",
  "hr",
  "img",
  "input",
  "link",
  "meta",
  "param",
  "source",
  "track",
  "wbr"
]);
const HTML_NAMED_ENTITIES = Object.freeze({
  amp: "&",
  apos: "'",
  gt: ">",
  lt: "<",
  nbsp: " ",
  quot: "\"",
  ndash: "–",
  mdash: "—",
  hellip: "…",
  copy: "©",
  reg: "®",
  trade: "™",
  laquo: "«",
  raquo: "»",
  ldquo: "“",
  rdquo: "”",
  lsquo: "‘",
  rsquo: "’",
  middot: "·",
  bull: "•"
});

function createError(code, message, details = {}) {
  const error = new Error(message);
  error.code = code;
  Object.assign(error, details);
  return error;
}

function normalizeHostname(hostname) {
  return String(hostname || "")
    .trim()
    .toLowerCase()
    .replace(/^\[|\]$/g, "")
    .replace(/\.$/, "");
}

function isLoopbackHost(hostname) {
  const host = normalizeHostname(hostname);
  if (!host) return false;
  if (host === "localhost" || host.endsWith(".localhost")) return true;
  const version = net.isIP(host);
  if (version === 4) return host.split(".")[0] === "127";
  if (version === 6) {
    return host === "::1" ||
      host === "0:0:0:0:0:0:0:1" ||
      host === "0:0:0:0:0:0:0:0" ||
      /^0*:0*:0*:0*:0*:0*:0*:0*1$/.test(host);
  }
  return false;
}

function mappedIpv4FromIpv6(address) {
  const normalized = address.toLowerCase();
  const match = normalized.match(/^::ffff:(\d+\.\d+\.\d+\.\d+)$/);
  if (match) return match[1];
  const hexMatch = normalized.match(/^::ffff:([0-9a-f]{1,4}):([0-9a-f]{1,4})$/);
  if (!hexMatch) return null;
  const high = Number.parseInt(hexMatch[1], 16);
  const low = Number.parseInt(hexMatch[2], 16);
  return [
    (high >> 8) & 255,
    high & 255,
    (low >> 8) & 255,
    low & 255
  ].join(".");
}

function isPrivateIpv4(address) {
  const octets = address.split(".").map(Number);
  if (octets.length !== 4 || octets.some((value) => !Number.isInteger(value) || value < 0 || value > 255)) {
    return false;
  }
  const [first, second, third] = octets;
  if (first === 0 || first === 10 || first === 127) return true;
  if (first >= 224) return true;
  if (first === 100 && second >= 64 && second <= 127) return true;
  if (first === 169 && second === 254) return true;
  if (first === 172 && second >= 16 && second <= 31) return true;
  if (first === 192 && second === 168) return true;
  if (first === 192 && second === 0 && third === 0) return true;
  if (first === 192 && second === 0 && third === 2) return true;
  if (first === 198 && (second === 18 || second === 19)) return true;
  if (first === 198 && second === 51 && third === 100) return true;
  if (first === 203 && second === 0 && third === 113) return true;
  return false;
}

function isPrivateAddress(address) {
  const host = normalizeHostname(address);
  if (!host) return true;
  const version = net.isIP(host);
  if (version === 4) return isPrivateIpv4(host);
  if (version === 6) {
    if (host === "::" || host === "::1") return true;
    const mapped = mappedIpv4FromIpv6(host);
    if (mapped) return isPrivateIpv4(mapped);
    const firstHextet = Number.parseInt(host.split(":")[0] || "0", 16);
    if ((firstHextet & 0xfe00) === 0xfc00) return true;
    if ((firstHextet & 0xffc0) === 0xfe80) return true;
    if ((firstHextet & 0xff00) === 0xff00) return true;
    if (host.startsWith("2001:db8:")) return true;
    return false;
  }
  const normalized = host.replace(/\.$/, "");
  return normalized === "localhost" ||
    normalized.endsWith(".localhost") ||
    normalized.endsWith(".local") ||
    normalized.endsWith(".internal") ||
    normalized.endsWith(".home.arpa");
}

function normalizeEndpoint(rawEndpoint) {
  const raw = String(rawEndpoint || "").trim();
  if (!raw) {
    throw createError("AI_INVALID_ENDPOINT", "模型服务地址不能为空");
  }

  let parsed;
  try {
    parsed = new URL(raw);
  } catch {
    throw createError("AI_INVALID_ENDPOINT", "模型服务地址格式无效");
  }

  if (!["http:", "https:"].includes(parsed.protocol)) {
    throw createError("AI_INVALID_ENDPOINT", "模型服务仅支持 HTTP 或 HTTPS");
  }
  if (parsed.username || parsed.password) {
    throw createError("AI_INVALID_ENDPOINT", "模型服务地址不能包含认证信息");
  }
  if (!parsed.hostname) {
    throw createError("AI_INVALID_ENDPOINT", "模型服务地址缺少主机名");
  }
  if (parsed.protocol === "http:" && !isLoopbackHost(parsed.hostname)) {
    throw createError("AI_INVALID_ENDPOINT", "远程模型服务必须使用 HTTPS");
  }

  parsed.hash = "";
  parsed.search = "";
  let pathname = parsed.pathname.replace(/\/+/g, "/").replace(/\/+$/, "");
  pathname = pathname.replace(/\/(?:chat\/completions|models)$/i, "");
  if (!pathname.endsWith("/v1")) {
    pathname = `${pathname}/v1`;
  }
  if (!pathname.startsWith("/")) pathname = `/${pathname}`;
  parsed.pathname = pathname.replace(/\/+$/, "");
  return parsed.toString().replace(/\/$/, "");
}

function providerEndpoint(provider, options = {}) {
  const value = typeof provider === "string"
    ? provider
    : provider && typeof provider === "object"
      ? provider.endpoint ?? provider.baseUrl ?? provider.baseURL ?? provider.url
      : "";
  return normalizeEndpoint(options.endpoint ?? value);
}

function providerApiKey(provider, options = {}) {
  if (options.apiKey !== undefined) return String(options.apiKey || "");
  if (options.api_key !== undefined) return String(options.api_key || "");
  if (typeof provider === "object" && provider) {
    return String(provider.apiKey ?? provider.api_key ?? provider.key ?? "");
  }
  return "";
}

function providerModel(provider, options = {}) {
  if (options.model) return String(options.model).trim();
  if (options.modelId) return String(options.modelId).trim();
  if (typeof provider === "object" && provider) {
    if (provider.model) return String(provider.model).trim();
    if (Array.isArray(provider.models)) {
      const first = provider.models[0];
      if (typeof first === "string") return first.trim();
      if (first && typeof first === "object") {
        return String(first.model_id ?? first.id ?? first.name ?? first.value ?? "").trim();
      }
    }
  }
  return "";
}

function endpointUrl(base, suffix, query) {
  const normalized = normalizeEndpoint(base);
  const path = String(suffix || "").replace(/^\/+/, "");
  const target = new URL(`${normalized}/${path}`);
  if (query && typeof query === "object") {
    for (const [key, value] of Object.entries(query)) {
      if (value !== undefined && value !== null) {
        target.searchParams.set(key, String(value));
      }
    }
  }
  return target.toString();
}

function redactSecret(text, secret) {
  return redactSecretsInText(text, secret, { minLength: 3 });
}

function cleanMessage(value, secret = "") {
  const text = redactSecret(String(value ?? ""), secret)
    .replace(/<style[\s\S]*?<\/style>/gi, " ")
    .replace(/<script[\s\S]*?<\/script>/gi, " ")
    .replace(/<[^>]+>/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  return text.slice(0, 400);
}

function errorMessageFromBody(body, fallback, secret = "") {
  if (body && typeof body === "object") {
    const candidates = [
      body.error?.message,
      body.error,
      body.message,
      body.msg,
      body.detail,
      body.data?.message,
      body.data?.msg
    ];
    const match = candidates.find((value) => typeof value === "string" && value.trim());
    if (match) return cleanMessage(match, secret);
  }
  return cleanMessage(fallback, secret);
}

function resolveRuntimeOptions(defaults, options = {}) {
  const fetchImpl = options.fetchImpl || defaults.fetchImpl;
  if (typeof fetchImpl !== "function") {
    throw createError("AI_CONFIG", "当前环境不支持网络请求");
  }
  return {
    fetchImpl,
    pinDns: options.pinDns === undefined
      ? defaults.pinDns
      : Boolean(options.pinDns),
    lookupImpl: options.lookupImpl || defaults.lookupImpl,
    fsImpl: options.fsImpl || defaults.fsImpl,
    timeoutMs: Number.isFinite(Number(options.timeoutMs))
      ? Math.max(1, Number(options.timeoutMs))
      : defaults.timeoutMs,
    maxKnowledgeBytes: Number.isFinite(Number(options.maxBytes))
      ? Math.max(1, Number(options.maxBytes))
      : Number.isFinite(Number(options.maxKnowledgeBytes))
        ? Math.max(1, Number(options.maxKnowledgeBytes))
        : defaults.maxKnowledgeBytes,
    maxResponseBytes: Number.isFinite(Number(options.maxResponseBytes))
      ? Math.max(1, Number(options.maxResponseBytes))
      : defaults.maxResponseBytes,
    allowPrivateKnowledgeHosts: options.allowPrivateKnowledgeHosts === undefined
      ? defaults.allowPrivateKnowledgeHosts
      : Boolean(options.allowPrivateKnowledgeHosts)
  };
}

async function readResponseTextLimited(response, maxBytes) {
  const declared = Number(response.headers?.get?.("content-length"));
  if (Number.isFinite(declared) && declared > maxBytes) {
    throw createError(
      "AI_RESPONSE_TOO_LARGE",
      `模型服务响应超过最大限制 ${maxBytes} 字节`
    );
  }

  if (response.body && typeof response.body.getReader === "function") {
    const reader = response.body.getReader();
    const chunks = [];
    let total = 0;
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        const chunk = Buffer.from(value);
        total += chunk.length;
        if (total > maxBytes) {
          await reader.cancel().catch(() => {});
          throw createError(
            "AI_RESPONSE_TOO_LARGE",
            `模型服务响应超过最大限制 ${maxBytes} 字节`
          );
        }
        chunks.push(chunk);
      }
    } finally {
      reader.releaseLock();
    }
    return Buffer.concat(chunks).toString("utf8");
  }

  const text = await response.text();
  if (Buffer.byteLength(text, "utf8") > maxBytes) {
    throw createError(
      "AI_RESPONSE_TOO_LARGE",
      `模型服务响应超过最大限制 ${maxBytes} 字节`
    );
  }
  return text;
}

async function validateModelHop(
  rawUrl,
  initialLoopback,
  isRedirect = false,
  lookupImpl
) {
  let parsed;
  try {
    parsed = new URL(String(rawUrl || "").trim());
  } catch {
    throw createError("AI_INVALID_REDIRECT", "模型服务重定向地址无效");
  }
  if (!["http:", "https:"].includes(parsed.protocol)) {
    throw createError("AI_INVALID_REDIRECT", "模型服务重定向协议无效");
  }
  if (parsed.username || parsed.password) {
    throw createError("AI_INVALID_REDIRECT", "模型服务重定向地址不能包含认证信息");
  }
  const loopback = isLoopbackHost(parsed.hostname);
  if (parsed.protocol === "http:" && !loopback) {
    throw createError("AI_INVALID_REDIRECT", "模型服务重定向不能降级为不安全 HTTP");
  }
  if (isRedirect && !initialLoopback && (loopback || isPrivateAddress(parsed.hostname))) {
    throw createError(
      "AI_INVALID_REDIRECT",
      "远程模型服务不能重定向到本机、私有或保留地址"
    );
  }
  if (isRedirect && !initialLoopback && !loopback) {
    const host = normalizeHostname(parsed.hostname);
    if (!net.isIP(host)) {
      let addresses;
      try {
        addresses = await resolveAddresses(host, lookupImpl);
      } catch {
        throw createError(
          "AI_INVALID_REDIRECT",
          "远程模型服务重定向目标域名无法解析"
        );
      }
      if (!addresses.length) {
        throw createError(
          "AI_INVALID_REDIRECT",
          "远程模型服务重定向目标域名没有可用地址"
        );
      }
      if (addresses.some((address) => isPrivateAddress(address))) {
        throw createError(
          "AI_INVALID_REDIRECT",
          "远程模型服务不能重定向到解析为私有或保留地址的域名"
        );
      }
    }
  }
  parsed.hash = "";
  return parsed;
}

function combineSignals(userSignal, controller) {
  if (!userSignal) return () => {};
  if (userSignal.aborted) {
    controller.abort(userSignal.reason);
    return () => {};
  }
  const listener = () => {
    try {
      controller.abort(userSignal.reason);
    } catch {
      controller.abort();
    }
  };
  userSignal.addEventListener("abort", listener, { once: true });
  return () => userSignal.removeEventListener("abort", listener);
}

async function requestJson({
  fetchImpl,
  url,
  method = "GET",
  apiKey = "",
  payload,
  timeoutMs,
  signal,
  maxResponseBytes,
  lookupImpl
}) {
  const controller = new AbortController();
  let timedOut = false;
  const timeout = setTimeout(() => {
    timedOut = true;
    try {
      controller.abort();
    } catch {}
  }, timeoutMs);
  timeout.unref?.();
  const removeUserSignal = combineSignals(signal, controller);

  const initial = await validateModelHop(
    url,
    isLoopbackHost(new URL(url).hostname),
    false,
    lookupImpl
  );
  const initialOrigin = initial.origin;
  const initialLoopback = isLoopbackHost(initial.hostname);
  const maxRedirects = 3;

  try {
    let current = initial;
    for (let redirect = 0; redirect <= maxRedirects; redirect += 1) {
      const headers = {
        Accept: "application/json",
        "User-Agent": "OrbitDesk/1.0"
      };
      if (apiKey && current.origin === initialOrigin) {
        headers.Authorization = `Bearer ${apiKey}`;
      }
      if (payload !== undefined) headers["Content-Type"] = "application/json";

      const response = await fetchImpl(current.toString(), {
        method,
        headers,
        body: payload === undefined ? undefined : JSON.stringify(payload),
        redirect: "manual",
        signal: controller.signal
      });

      const status = Number(response.status || 0);
      if ([301, 302, 303, 307, 308].includes(status)) {
        if (typeof response.body?.cancel === "function") {
          response.body.cancel().catch(() => {});
        }
        if (redirect === maxRedirects) {
          throw createError("AI_REDIRECT_LIMIT", "模型服务重定向次数过多");
        }
        const location = response.headers?.get?.("location");
        if (!location) {
          throw createError("AI_INVALID_REDIRECT", "模型服务重定向缺少目标地址");
        }
        current = await validateModelHop(
          new URL(location, current).toString(),
          initialLoopback,
          true,
          lookupImpl
        );
        if (status === 303) method = "GET";
        continue;
      }

      const text = await readResponseTextLimited(response, maxResponseBytes);
      let data = null;
      if (text.trim()) {
        try {
          data = JSON.parse(text);
        } catch {
          if (response.ok) {
            throw createError(
              "AI_INVALID_RESPONSE",
              `模型服务返回了无效 JSON (${status})`
            );
          }
        }
      }

      if (!response.ok) {
        const message = errorMessageFromBody(
          data,
          `模型服务请求失败 (${status} ${response.statusText || ""})`,
          apiKey
        );
        throw createError(
          "AI_HTTP",
          message || `模型服务请求失败 (${status})`,
          { status }
        );
      }
      if (data === null) {
        throw createError("AI_INVALID_RESPONSE", "模型服务返回了空响应");
      }
      return data;
    }
    throw createError("AI_REDIRECT_LIMIT", "模型服务重定向次数过多");
  } catch (error) {
    if (error && error.code && String(error.code).startsWith("AI_")) throw error;
    if (timedOut) {
      throw createError("AI_TIMEOUT", "模型服务请求超时");
    }
    if (signal?.aborted) {
      throw createError("AI_CANCELLED", "模型服务请求已取消");
    }
    throw createError(
      "AI_NETWORK",
      cleanMessage(error?.message || "无法连接模型服务", apiKey)
    );
  } finally {
    clearTimeout(timeout);
    removeUserSignal();
  }
}

function reasoningTextFromValue(value) {
  if (typeof value === "string") return value;
  if (Array.isArray(value)) {
    return value.map((part) => {
      if (typeof part === "string") return part;
      if (part && typeof part === "object") {
        if (typeof part.text === "string") return part.text;
        if (typeof part.content === "string") return part.content;
      }
      return "";
    }).join("");
  }
  if (value && typeof value === "object") {
    if (typeof value.text === "string") return value.text;
    if (typeof value.content === "string") return value.content;
  }
  return "";
}

function extractReasoningText(data) {
  const choice = data?.choices?.[0] || {};
  return [
    choice.message?.reasoning_content,
    choice.message?.reasoning,
    choice.message?.thinking,
    choice.reasoning_content,
    choice.reasoning,
    data?.reasoning_content,
    data?.reasoning
  ].map(reasoningTextFromValue).find(Boolean) || "";
}

async function requestEventStream({
  fetchImpl,
  url,
  apiKey = "",
  payload,
  timeoutMs,
  signal,
  maxResponseBytes,
  onDelta,
  lookupImpl
}) {
  const controller = new AbortController();
  let timedOut = false;
  const timeout = setTimeout(() => {
    timedOut = true;
    try {
      controller.abort();
    } catch {}
  }, timeoutMs);
  timeout.unref?.();
  const removeUserSignal = combineSignals(signal, controller);
  const initial = await validateModelHop(
    url,
    isLoopbackHost(new URL(url).hostname),
    false,
    lookupImpl
  );
  const initialOrigin = initial.origin;
  const initialLoopback = isLoopbackHost(initial.hostname);
  const maxRedirects = 3;

  const state = {
    content: "",
    reasoning: "",
    toolCalls: [],
    finishReason: null,
    model: "",
    usage: null
  };
  const applyDelta = (payloadData) => {
    if (payloadData?.error) {
      throw createError(
        "AI_RESPONSE_ERROR",
        errorMessageFromBody(payloadData, "模型服务返回错误", apiKey)
      );
    }
    const choice = Array.isArray(payloadData?.choices) ? payloadData.choices[0] : null;
    if (payloadData?.model) state.model = String(payloadData.model);
    if (payloadData?.usage) state.usage = payloadData.usage;
    if (!choice) return;
    if (choice.finish_reason !== undefined && choice.finish_reason !== null) {
      state.finishReason = choice.finish_reason;
    }
    const delta = choice.delta || choice.message || {};
    const contentDelta = responseTextFromContent(delta.content ?? choice.text ?? "");
    const reasoningDelta = reasonText(delta);
    if (Array.isArray(delta.tool_calls)) {
      for (const part of delta.tool_calls) {
        const rawIndex = part?.index;
        let index;
        if (rawIndex === undefined || rawIndex === null) {
          index = state.toolCalls.length;
          if (index >= MAX_TOOL_CALLS) {
            throw createError(
              "AI_RESPONSE_ERROR",
              `模型服务返回的工具调用数量超过上限 ${MAX_TOOL_CALLS}`
            );
          }
        } else {
          const numericIndex = typeof rawIndex === "number"
            ? rawIndex
            : (typeof rawIndex === "string" && rawIndex.trim() !== ""
              ? Number(rawIndex)
              : Number.NaN);
          if (!Number.isInteger(numericIndex) || numericIndex < 0 ||
              numericIndex >= MAX_TOOL_CALLS) {
            throw createError(
              "AI_RESPONSE_ERROR",
              `模型服务返回了无效的工具调用索引: ${String(rawIndex)}`
            );
          }
          index = numericIndex;
        }
        if (!state.toolCalls[index]) {
          state.toolCalls[index] = {
            id: "",
            type: "function",
            function: { name: "", arguments: "" }
          };
        }
        const current = state.toolCalls[index];
        if (part?.id) current.id = String(part.id);
        if (part?.type) current.type = String(part.type);
        if (part?.function?.name) {
          current.function.name = `${current.function.name}${String(part.function.name)}`;
        }
        if (part?.function?.arguments) {
          current.function.arguments = `${current.function.arguments}${String(part.function.arguments)}`;
        }
      }
    }
    if (contentDelta) state.content += contentDelta;
    if (reasoningDelta) state.reasoning += reasoningDelta;
    if (contentDelta || reasoningDelta) {
      onDelta?.({
        content: contentDelta,
        reasoning: reasoningDelta
      });
    }
  };
  const reasonText = (value) => {
    if (!value || typeof value !== "object") return "";
    return [
      value.reasoning_content,
      value.reasoning,
      value.thinking
    ].map(reasoningTextFromValue).find(Boolean) || "";
  };
  const consumeFrame = (frame) => {
    let event = "";
    for (const rawLine of String(frame || "").split(/\r?\n/)) {
      if (rawLine.startsWith("event:")) event = rawLine.slice(6).trim();
    }
    const dataLines = String(frame || "")
      .split(/\r?\n/)
      .filter((line) => line.startsWith("data:"))
      .map((line) => line.slice(5).replace(/^ /, ""));
    if (!dataLines.length) return;
    const rawData = dataLines.join("\n").trim();
    if (!rawData || rawData === "[DONE]") return;
    let parsed;
    try {
      parsed = JSON.parse(rawData);
    } catch {
      if (event === "error") {
        throw createError("AI_RESPONSE_ERROR", cleanMessage(rawData, apiKey) || "模型流式响应错误");
      }
      return;
    }
    applyDelta(parsed);
  };

  try {
    let current = initial;
    for (let redirect = 0; redirect <= maxRedirects; redirect += 1) {
      const headers = {
        Accept: "text/event-stream, application/json",
        "Content-Type": "application/json",
        "User-Agent": "OrbitDesk/1.0"
      };
      if (apiKey && current.origin === initialOrigin) {
        headers.Authorization = `Bearer ${apiKey}`;
      }
      const response = await fetchImpl(current.toString(), {
        method: "POST",
        headers,
        body: JSON.stringify(payload),
        redirect: "manual",
        signal: controller.signal
      });
      const status = Number(response.status || 0);
      if ([301, 302, 303, 307, 308].includes(status)) {
        if (typeof response.body?.cancel === "function") {
          response.body.cancel().catch(() => {});
        }
        if (redirect === maxRedirects) {
          throw createError("AI_REDIRECT_LIMIT", "模型服务重定向次数过多");
        }
        const location = response.headers?.get?.("location");
        if (!location) {
          throw createError("AI_INVALID_REDIRECT", "模型服务重定向缺少目标地址");
        }
        current = await validateModelHop(
          new URL(location, current).toString(),
          initialLoopback,
          true,
          lookupImpl
        );
        continue;
      }
      if (!response.ok) {
        const text = await readResponseTextLimited(response, maxResponseBytes).catch(() => "");
        let data = null;
        try {
          data = text.trim() ? JSON.parse(text) : null;
        } catch {}
        throw createError(
          "AI_HTTP",
          errorMessageFromBody(
            data,
            `模型服务请求失败 (${status} ${response.statusText || ""})`,
            apiKey
          ),
          { status }
        );
      }
      const contentType = String(response.headers?.get?.("content-type") || "").toLowerCase();
      if (!contentType.includes("text/event-stream") || typeof response.body?.getReader !== "function") {
        const text = await readResponseTextLimited(response, maxResponseBytes);
        let data;
        try {
          data = JSON.parse(text);
        } catch {
          throw createError("AI_INVALID_RESPONSE", "模型服务返回了无效 JSON");
        }
        const content = extractResponseText(data);
        const reasoning = extractReasoningText(data);
        if (content) onDelta?.({ content, reasoning });
        return {
          content,
          reasoning,
          usage: normalizeUsage(data.usage),
          model: String(data.model || payload.model || ""),
          finishReason: data.choices?.[0]?.finish_reason ?? null,
          toolCalls: Array.isArray(data.choices?.[0]?.message?.tool_calls)
            ? data.choices[0].message.tool_calls
            : [],
          raw: data
        };
      }
      const reader = response.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";
      let total = 0;
      try {
        for (;;) {
          const { done, value } = await reader.read();
          if (done) break;
          const chunk = Buffer.from(value);
          total += chunk.length;
          if (total > maxResponseBytes) {
            await reader.cancel().catch(() => {});
            throw createError(
              "AI_RESPONSE_TOO_LARGE",
              `模型服务响应超过最大限制 ${maxResponseBytes} 字节`
            );
          }
          buffer += decoder.decode(chunk, { stream: true }).replace(/\r\n/g, "\n");
          let separator = buffer.indexOf("\n\n");
          while (separator >= 0) {
            consumeFrame(buffer.slice(0, separator));
            buffer = buffer.slice(separator + 2);
            separator = buffer.indexOf("\n\n");
          }
        }
        buffer += decoder.decode().replace(/\r\n/g, "\n");
        if (buffer.trim()) consumeFrame(buffer);
      } finally {
        try {
          reader.releaseLock();
        } catch {}
      }
      return {
        content: state.content,
        reasoning: state.reasoning,
        usage: normalizeUsage(state.usage),
        model: state.model || String(payload.model || ""),
        finishReason: state.finishReason,
        toolCalls: state.toolCalls.filter(Boolean),
        raw: null
      };
    }
    throw createError("AI_REDIRECT_LIMIT", "模型服务重定向次数过多");
  } catch (error) {
    if (error && error.code && String(error.code).startsWith("AI_")) throw error;
    if (timedOut) throw createError("AI_TIMEOUT", "模型服务请求超时");
    if (signal?.aborted) throw createError("AI_CANCELLED", "模型服务请求已取消");
    throw createError("AI_NETWORK", cleanMessage(error?.message || "无法连接模型服务", apiKey));
  } finally {
    clearTimeout(timeout);
    removeUserSignal();
  }
}

function parseModelRows(data) {
  let rows = [];
  if (Array.isArray(data)) rows = data;
  else if (Array.isArray(data?.data)) rows = data.data;
  else if (Array.isArray(data?.models)) rows = data.models;
  else if (Array.isArray(data?.items)) rows = data.items;

  const seen = new Set();
  const details = [];
  for (const row of rows) {
    const id = typeof row === "string"
      ? row
      : String(row?.id ?? row?.name ?? row?.model ?? row?.value ?? "").trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    details.push(
      typeof row === "string"
        ? { id, ownedBy: "" }
        : {
            id,
            ownedBy: String(row.owned_by ?? row.ownedBy ?? row.owner ?? ""),
            created: row.created ?? null,
            raw: row
          }
    );
  }
  return {
    models: details.map((item) => item.id),
    details
  };
}

function responseTextFromContent(content) {
  if (typeof content === "string") return content;
  if (Array.isArray(content)) {
    return content.map((part) => {
      if (typeof part === "string") return part;
      if (part && typeof part === "object") {
        if (typeof part.text === "string") return part.text;
        if (part.text && typeof part.text.value === "string") return part.text.value;
        if (typeof part.content === "string") return part.content;
      }
      return "";
    }).join("");
  }
  if (content && typeof content === "object" && typeof content.text === "string") {
    return content.text;
  }
  return "";
}

function extractResponseText(data) {
  if (!data || typeof data !== "object") {
    throw createError("AI_INVALID_RESPONSE", "模型响应格式无效");
  }
  const choice = Array.isArray(data.choices) ? data.choices[0] : null;
  if (!choice) {
    if (data.error) {
      throw createError(
        "AI_RESPONSE_ERROR",
        errorMessageFromBody(data, "模型服务返回错误")
      );
    }
    throw createError("AI_INVALID_RESPONSE", "模型响应中没有 choices");
  }
  const content = responseTextFromContent(choice.message?.content ?? choice.content);
  const legacy = typeof choice.text === "string" ? choice.text : "";
  return content || legacy;
}

function normalizeMessages(messages) {
  if (typeof messages === "string") {
    return [{ role: "user", content: messages }];
  }
  if (!Array.isArray(messages) || !messages.length) {
    throw createError("AI_INVALID_INPUT", "messages 必须是非空数组");
  }
  return messages.map((message) => {
    if (!message || typeof message !== "object") {
      throw createError("AI_INVALID_INPUT", "messages 包含无效条目");
    }
    const role = String(message.role || "").trim();
    if (!role) throw createError("AI_INVALID_INPUT", "消息缺少 role");
    const content = message.content;
    if (typeof content !== "string" && !Array.isArray(content)) {
      throw createError("AI_INVALID_INPUT", "消息 content 格式无效");
    }
    return {
      ...message,
      role,
      content
    };
  });
}

function normalizeUsage(usage) {
  if (!usage || typeof usage !== "object") {
    return {
      promptTokens: 0,
      completionTokens: 0,
      totalTokens: 0
    };
  }
  return {
    promptTokens: Number(usage.prompt_tokens ?? usage.promptTokens ?? 0),
    completionTokens: Number(usage.completion_tokens ?? usage.completionTokens ?? 0),
    totalTokens: Number(usage.total_tokens ?? usage.totalTokens ?? 0),
    raw: usage
  };
}

function isPrivateHostnameSyntax(hostname) {
  const host = normalizeHostname(hostname);
  return host === "localhost" ||
    host.endsWith(".localhost") ||
    host.endsWith(".local") ||
    host.endsWith(".internal") ||
    host.endsWith(".home.arpa");
}

async function resolveAddresses(hostname, lookupImpl) {
  const lookup = lookupImpl || ((host) => dns.lookup(host, { all: true, verbatim: true }));
  const result = await lookup(hostname, { all: true, verbatim: true });
  if (!result) return [];
  const entries = Array.isArray(result) ? result : [result];
  return entries.map((entry) => {
    if (typeof entry === "string") return entry;
    return String(entry?.address || "").replace(/^\[|\]$/g, "");
  }).filter(Boolean);
}

function createPinnedLookup(addresses) {
  return (hostname, options, callback) => {
    const requestedFamily = typeof options === "number"
      ? options
      : (options && typeof options === "object" ? Number(options.family) : 0);
    const candidates = requestedFamily
      ? addresses.filter((address) => net.isIP(address) === requestedFamily)
      : addresses;
    if (!candidates.length) {
      const error = new Error(
        requestedFamily
          ? `没有可用的 IPv${requestedFamily} 地址`
          : "没有可用的主机地址"
      );
      error.code = "ENOTFOUND";
      callback(error);
      return;
    }
    const entries = candidates.map((address) => ({
      address,
      family: net.isIP(address) || 4
    }));
    if (options && typeof options === "object" && options.all) {
      callback(null, entries);
    } else {
      callback(null, entries[0].address, entries[0].family);
    }
  };
}

async function resolveSafeRemoteKnowledgeTarget(rawUrl, options = {}) {
  let parsed;
  try {
    parsed = new URL(String(rawUrl || "").trim());
  } catch {
    throw createError("KNOWLEDGE_INVALID_URL", "知识源地址格式无效");
  }
  if (!["http:", "https:"].includes(parsed.protocol)) {
    throw createError("KNOWLEDGE_INVALID_URL", "知识源仅支持 HTTP 或 HTTPS");
  }
  if (parsed.username || parsed.password) {
    throw createError("KNOWLEDGE_INVALID_URL", "知识源地址不能包含认证信息");
  }
  if (!parsed.hostname) {
    throw createError("KNOWLEDGE_INVALID_URL", "知识源地址缺少主机名");
  }

  if (options.allowPrivateKnowledgeHosts) {
    return { parsed, addresses: [] };
  }

  const host = normalizeHostname(parsed.hostname);
  if (isPrivateHostnameSyntax(host)) {
    throw createError("PRIVATE_HOST_REJECTED", "默认禁止访问本机或内网知识源地址");
  }

  if (net.isIP(host)) {
    if (isPrivateAddress(host)) {
      throw createError("PRIVATE_HOST_REJECTED", "默认禁止访问私有或保留地址");
    }
    return { parsed, addresses: [host] };
  }

  let addresses;
  try {
    addresses = await resolveAddresses(host, options.lookupImpl);
  } catch {
    throw createError("KNOWLEDGE_DNS_ERROR", "无法解析知识源主机");
  }
  if (!addresses.length) {
    throw createError("KNOWLEDGE_DNS_ERROR", "知识源主机没有可用地址");
  }
  if (addresses.some((address) => isPrivateAddress(address))) {
    throw createError("PRIVATE_HOST_REJECTED", "知识源主机解析到私有或保留地址");
  }
  return { parsed, addresses };
}

async function assertSafeRemoteKnowledgeUrl(rawUrl, options = {}) {
  const target = await resolveSafeRemoteKnowledgeTarget(rawUrl, options);
  return target.parsed;
}

function pinnedHttpGet(parsed, addresses, signal, headers, maxBytes) {
  return new Promise((resolve, reject) => {
    const transport = parsed.protocol === "https:" ? https : http;
    const defaultPort = parsed.protocol === "https:" ? 443 : 80;
    const hostname = normalizeHostname(parsed.hostname);
    const limit = Number.isFinite(Number(maxBytes)) && Number(maxBytes) > 0
      ? Number(maxBytes)
      : DEFAULT_MAX_KNOWLEDGE_BYTES;
    let settled = false;
    const finish = (callback, value) => {
      if (settled) return;
      settled = true;
      callback(value);
    };
    const request = transport.request({
      protocol: parsed.protocol,
      hostname,
      port: parsed.port || defaultPort,
      path: `${parsed.pathname}${parsed.search}`,
      method: "GET",
      headers: { ...headers, Host: parsed.host },
      servername: parsed.protocol === "https:" ? hostname : undefined,
      signal,
      lookup: createPinnedLookup(addresses)
    }, (response) => {
      const chunks = [];
      let total = 0;
      const declared = Number(response.headers?.["content-length"]);
      if (Number.isFinite(declared) && declared > limit) {
        const error = createError(
          "KNOWLEDGE_TOO_LARGE",
          `知识源超过最大限制 ${limit} 字节`,
          { maxBytes: limit }
        );
        response.destroy(error);
        finish(reject, error);
        return;
      }
      response.on("data", (chunk) => {
        if (settled) return;
        const buffer = Buffer.from(chunk);
        total += buffer.length;
        if (total > limit) {
          const error = createError(
            "KNOWLEDGE_TOO_LARGE",
            `知识源超过最大限制 ${limit} 字节`,
            { maxBytes: limit }
          );
          response.destroy(error);
          finish(reject, error);
          return;
        }
        chunks.push(buffer);
      });
      response.on("error", (error) => finish(reject, error));
      response.on("end", () => {
        const buffer = Buffer.concat(chunks);
        finish(resolve, {
          status: Number(response.statusCode || 0),
          ok: Number(response.statusCode || 0) >= 200 &&
            Number(response.statusCode || 0) < 300,
          headers: {
            get(name) {
              const value = response.headers[String(name || "").toLowerCase()];
              return Array.isArray(value) ? value.join(", ") : (value ?? null);
            }
          },
          body: {
            cancel: async () => {
              response.destroy();
            }
          },
          arrayBuffer: async () => buffer.buffer.slice(
            buffer.byteOffset,
            buffer.byteOffset + buffer.byteLength
          ),
          text: async () => buffer.toString("utf8")
        });
      });
    });
    request.on("error", (error) => finish(reject, error));
    request.end();
  });
}

function extensionFromName(value) {
  const raw = String(value || "").trim();
  if (!raw) return "";
  const withoutQuery = raw.split(/[?#]/)[0];
  let name = withoutQuery;
  try {
    name = decodeURIComponent(withoutQuery);
  } catch {}
  return path.extname(name).toLowerCase();
}

function knowledgeId(source, index = 0) {
  return String(source?.id || `knowledge-${index + 1}`);
}

function isLoadedKnowledgeDocument(item) {
  return Boolean(
    item &&
    typeof item === "object" &&
    typeof item.text === "string" &&
    ["ready", "unsupported", "error"].includes(item.status)
  );
}

function decodeUtf8(bytes) {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    throw createError("KNOWLEDGE_BINARY", "文件包含非 UTF-8 二进制内容");
  }
}

function ensureTextContent(text) {
  if (text.includes("\u0000")) {
    throw createError("KNOWLEDGE_BINARY", "文件包含二进制内容");
  }
  let controlCount = 0;
  for (let index = 0; index < Math.min(text.length, 8192); index += 1) {
    const code = text.charCodeAt(index);
    if (code < 32 && ![9, 10, 13].includes(code)) controlCount += 1;
  }
  if (controlCount > 32) {
    throw createError("KNOWLEDGE_BINARY", "文件包含大量二进制控制字符");
  }
  return text;
}

function isSafeDecodedCodePoint(codePoint) {
  return Number.isInteger(codePoint) &&
    codePoint > 0 &&
    codePoint <= 0x10ffff &&
    !(codePoint >= 0xd800 && codePoint <= 0xdfff) &&
    codePoint !== 0xfffe &&
    codePoint !== 0xffff &&
    (codePoint === 9 ||
      codePoint === 10 ||
      codePoint === 13 ||
      codePoint >= 32);
}

function decodeHtmlEntities(text) {
  return String(text || "").replace(
    /&(#x[0-9a-f]+|#\d+|[a-z][a-z0-9]+);/gi,
    (match, entity) => {
      const normalized = entity.toLowerCase();
      if (normalized.startsWith("#x")) {
        const codePoint = Number.parseInt(normalized.slice(2), 16);
        return isSafeDecodedCodePoint(codePoint)
          ? String.fromCodePoint(codePoint)
          : match;
      }
      if (normalized.startsWith("#")) {
        const codePoint = Number.parseInt(normalized.slice(1), 10);
        return isSafeDecodedCodePoint(codePoint)
          ? String.fromCodePoint(codePoint)
          : match;
      }
      return Object.prototype.hasOwnProperty.call(HTML_NAMED_ENTITIES, normalized)
        ? HTML_NAMED_ENTITIES[normalized]
        : match;
    }
  );
}

function extractHtmlText(htmlInput) {
  let html = String(htmlInput || "");
  html = html
    .replace(/<!--[\s\S]*?-->/g, " ")
    .replace(/<\?[\s\S]*?\?>/g, " ")
    .replace(/<!DOCTYPE[\s\S]*?>/gi, " ");

  const parts = [];
  let cursor = 0;
  const appendBlockBreak = () => {
    if (parts.length && !parts[parts.length - 1].endsWith("\n")) {
      parts.push("\n");
    }
  };

  while (cursor < html.length) {
    const tagStart = html.indexOf("<", cursor);
    if (tagStart === -1) {
      parts.push(decodeHtmlEntities(html.slice(cursor)));
      break;
    }
    if (tagStart > cursor) {
      parts.push(decodeHtmlEntities(html.slice(cursor, tagStart)));
    }
    const declarationEnd = html.startsWith("<![CDATA[", tagStart)
      ? html.indexOf("]]>", tagStart + 9)
      : -1;
    if (declarationEnd >= 0) {
      parts.push(html.slice(tagStart + 9, declarationEnd));
      cursor = declarationEnd + 3;
      continue;
    }
    let tagEnd = tagStart + 1;
    let quote = "";
    while (tagEnd < html.length) {
      const char = html[tagEnd];
      if (quote) {
        if (char === quote) quote = "";
      } else if (char === "\"" || char === "'") {
        quote = char;
      } else if (char === ">") {
        break;
      }
      tagEnd += 1;
    }
    if (tagEnd >= html.length) {
      parts.push(decodeHtmlEntities(html.slice(tagStart)));
      break;
    }
    const rawTag = html.slice(tagStart + 1, tagEnd);
    const isClosing = rawTag.startsWith("/");
    const nameMatch = rawTag.slice(isClosing ? 1 : 0).match(/^[A-Za-z][A-Za-z0-9:-]*/);
    const tagName = (nameMatch?.[0] || "").toLowerCase();
    const selfClosing = /\/\s*$/.test(rawTag) || HTML_VOID_TAGS.has(tagName);

    if (HTML_IGNORED_TAGS.has(tagName)) {
      if (isClosing || selfClosing) {
        if (HTML_BLOCK_TAGS.has(tagName)) appendBlockBreak();
      } else {
        const closePattern = new RegExp(`<\\/${tagName}\\s*>`, "ig");
        closePattern.lastIndex = tagEnd + 1;
        const closeMatch = closePattern.exec(html);
        if (closeMatch) {
          if (HTML_BLOCK_TAGS.has(tagName)) appendBlockBreak();
          cursor = closeMatch.index + closeMatch[0].length;
          continue;
        }
      }
    } else if (HTML_BLOCK_TAGS.has(tagName)) {
      appendBlockBreak();
    } else if (tagName === "tr" || tagName === "td" || tagName === "th") {
      if (parts.length && !parts[parts.length - 1].endsWith(" ")) {
        parts.push(" ");
      }
    }

    cursor = tagEnd + 1;
  }

  return parts
    .join("")
    .replace(/\r\n?/g, "\n")
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n[ \t]+/g, "\n")
    .replace(/[ \t]{2,}/g, " ")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

const findZipEndOfCentralDirectory = findEndOfCentralDirectory;
const normalizeZipEntryName = normalizeZipName;

function parseDocxDocumentXml(bytes, maxUncompressedBytes) {
  if (!Buffer.isBuffer(bytes) || bytes.length < 22) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX 文件头不完整");
  }
  if (bytes.length >= 20 && bytes.readUInt32LE(bytes.length - 20) === 0x06064b50) {
    throw createError("KNOWLEDGE_UNSUPPORTED", "不支持 ZIP64 格式的 DOCX 文档");
  }
  const eocdOffset = findZipEndOfCentralDirectory(bytes);
  if (eocdOffset < 0) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX 文件缺少 ZIP central directory");
  }
  const diskNumber = bytes.readUInt16LE(eocdOffset + 4);
  const centralDisk = bytes.readUInt16LE(eocdOffset + 6);
  const entryCount = bytes.readUInt16LE(eocdOffset + 10);
  const centralSize = bytes.readUInt32LE(eocdOffset + 12);
  const centralOffset = bytes.readUInt32LE(eocdOffset + 16);
  if (diskNumber !== 0 || centralDisk !== 0) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "不支持多卷 DOCX/ZIP 文件");
  }
  if (entryCount === 0xffff || centralSize === 0xffffffff || centralOffset === 0xffffffff) {
    throw createError("KNOWLEDGE_UNSUPPORTED", "不支持 ZIP64 格式的 DOCX 文档");
  }
  if (centralOffset < 0 || centralOffset + centralSize > eocdOffset) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX central directory 越界");
  }
  if (centralOffset + centralSize !== eocdOffset) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX central directory 边界不一致");
  }

  let cursor = centralOffset;
  let located = null;
  const centralEnd = centralOffset + centralSize;
  for (let index = 0; index < entryCount; index += 1) {
    if (cursor + 46 > centralEnd || bytes.readUInt32LE(cursor) !== 0x02014b50) {
      throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX ZIP 条目结构损坏");
    }
    const flags = bytes.readUInt16LE(cursor + 8);
    const compression = bytes.readUInt16LE(cursor + 10);
    const declaredCrc = bytes.readUInt32LE(cursor + 16);
    const compressedSize = bytes.readUInt32LE(cursor + 20);
    const uncompressedSize = bytes.readUInt32LE(cursor + 24);
    const nameLength = bytes.readUInt16LE(cursor + 28);
    const extraLength = bytes.readUInt16LE(cursor + 30);
    const commentLength = bytes.readUInt16LE(cursor + 32);
    const localOffset = bytes.readUInt32LE(cursor + 42);
    const nameStart = cursor + 46;
    const nameEnd = nameStart + nameLength;
    if (nameEnd > centralEnd) {
      throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX ZIP 条目名称越界");
    }
    if (nameEnd + extraLength + commentLength > centralEnd) {
      throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX ZIP 条目附加数据越界");
    }
    const decodedName = bytes.subarray(nameStart, nameEnd).toString(
      flags & 0x0800 ? "utf8" : "latin1"
    );
    const safeName = normalizeZipEntryName(decodedName);
    const nextCursor = nameEnd + extraLength + commentLength;
    if (safeName === "word/document.xml") {
      if (located) {
        throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX 中存在重复正文档体条目");
      }
      if (flags & 0x0001) {
        throw createError("KNOWLEDGE_UNSUPPORTED", "不支持加密的 DOCX 文档");
      }
      if (![0, 8].includes(compression)) {
        throw createError("KNOWLEDGE_UNSUPPORTED", "DOCX 使用了不支持的压缩方式");
      }
      if (uncompressedSize > maxUncompressedBytes ||
          compressedSize > maxUncompressedBytes) {
        throw createError(
          "KNOWLEDGE_DOCX_TOO_LARGE",
          `DOCX 正文字体超过安全解压上限 ${maxUncompressedBytes} 字节`
        );
      }
      located = {
        flags,
        compression,
        declaredCrc,
        compressedSize,
        uncompressedSize,
        safeName,
        localOffset,
        nextCursor
      };
    }
    if (!safeName && decodedName) {
      throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX ZIP 条目名称不安全");
    }
    cursor = nextCursor;
  }
  if (cursor !== centralEnd) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX ZIP 目录长度与条目不一致");
  }

  if (!located) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX 中缺少 word/document.xml");
  }
  const local = located.localOffset;
  if (local + 30 > bytes.length || bytes.readUInt32LE(local) !== 0x04034b50) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX local file header 损坏");
  }
  const localNameLength = bytes.readUInt16LE(local + 26);
  const localExtraLength = bytes.readUInt16LE(local + 28);
  const localNameStart = local + 30;
  if (localNameStart + localNameLength + localExtraLength > bytes.length) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX local file header 越界");
  }
  const localFlags = bytes.readUInt16LE(local + 6);
  const localCompression = bytes.readUInt16LE(local + 8);
  const usesDataDescriptor = Boolean(localFlags & 0x0008);
  const localName = normalizeZipEntryName(
    bytes.subarray(localNameStart, localNameStart + localNameLength).toString(
      localFlags & 0x0800 ? "utf8" : "latin1"
    )
  );
  if (localName !== located.safeName ||
      localCompression !== located.compression) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX local header 与目录不一致");
  }
  const dataStart = local + 30 + localNameLength + localExtraLength;
  const dataEnd = dataStart + located.compressedSize;
  if (dataEnd > bytes.length) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX 正文压缩数据越界");
  }
  if (!usesDataDescriptor) {
    const localCrc = bytes.readUInt32LE(local + 14);
    if (localCrc !== located.declaredCrc) {
      throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX CRC 元数据不一致");
    }
  }
  const compressed = bytes.subarray(dataStart, dataEnd);
  let xmlBytes;
  if (located.compression === 0) {
    xmlBytes = compressed;
  } else {
    let inflated;
    const outputLimit = Math.min(
      maxUncompressedBytes + 1,
      located.uncompressedSize > 0
        ? located.uncompressedSize + 1
        : maxUncompressedBytes + 1
    );
    try {
      inflated = zlib.inflateRawSync(compressed, {
        maxOutputLength: outputLimit
      });
    } catch (error) {
      const message = String(error?.message || "").toLowerCase();
      if (error?.code === "Z_BUF_ERROR" || message.includes("buffer")) {
        throw createError(
          "KNOWLEDGE_DOCX_TOO_LARGE",
          `DOCX 正文解压后超过安全上限 ${maxUncompressedBytes} 字节`
        );
      }
      throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX 正文解压失败");
    }
    if (inflated.length > maxUncompressedBytes) {
      throw createError(
        "KNOWLEDGE_DOCX_TOO_LARGE",
        `DOCX 正文解压后超过安全上限 ${maxUncompressedBytes} 字节`
      );
    }
    xmlBytes = Buffer.from(inflated);
  }
  if (xmlBytes.length > maxUncompressedBytes) {
    throw createError(
      "KNOWLEDGE_DOCX_TOO_LARGE",
      `DOCX 正文解压后超过安全上限 ${maxUncompressedBytes} 字节`
    );
  }
  if (located.uncompressedSize > 0 && xmlBytes.length !== located.uncompressedSize) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX 解压长度与目录声明不一致");
  }
  if (crc32Buffer(xmlBytes) !== located.declaredCrc) {
    throw createError("KNOWLEDGE_DOCX_INVALID", "DOCX 正文 CRC 校验失败");
  }
  return ensureTextContent(decodeUtf8(xmlBytes));
}

function decodeXmlEntities(text) {
  return String(text || "").replace(
    /&(#x[0-9a-f]+|#\d+|amp|apos|gt|lt|quot);/gi,
    (match, entity) => {
      const normalized = entity.toLowerCase();
      if (normalized === "amp") return "&";
      if (normalized === "apos") return "'";
      if (normalized === "gt") return ">";
      if (normalized === "lt") return "<";
      if (normalized === "quot") return "\"";
      if (normalized.startsWith("#x")) {
        const codePoint = Number.parseInt(normalized.slice(2), 16);
        return isSafeDecodedCodePoint(codePoint)
          ? String.fromCodePoint(codePoint)
          : match;
      }
      const codePoint = Number.parseInt(normalized.slice(1), 10);
      return isSafeDecodedCodePoint(codePoint)
        ? String.fromCodePoint(codePoint)
        : match;
    }
  );
}

function extractDocxInlineText(fragment) {
  const tokenPattern = /<w:t\b[^>]*>([\s\S]*?)<\/w:t>|<w:br\b[^>]*\/?>|<w:cr\b[^>]*\/?>|<w:tab\b[^>]*\/?>/gi;
  const parts = [];
  let match;
  while ((match = tokenPattern.exec(fragment)) !== null) {
    if (match[1] !== undefined) {
      parts.push(decodeXmlEntities(match[1]));
    } else if (/^<w:tab\b/i.test(match[0])) {
      parts.push("\t");
    } else {
      parts.push("\n");
    }
  }
  return parts.join("");
}

function extractDocxTextFromXml(xml) {
  const paragraphs = [];
  const paragraphPattern = /<w:p\b[^>]*>([\s\S]*?)<\/w:p>/gi;
  let paragraphMatch;
  while ((paragraphMatch = paragraphPattern.exec(xml)) !== null) {
    paragraphs.push(extractDocxInlineText(paragraphMatch[1]));
  }
  if (!paragraphs.length) {
    const fallback = extractDocxInlineText(xml);
    if (fallback) paragraphs.push(fallback);
  }
  return paragraphs
    .join("\n")
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((line) => line.replace(/^[ \u00a0]+|[ \u00a0]+$/g, ""))
    .filter((line) => line.length > 0)
    .join("\n")
    .trim();
}

function extractDocxText(bytes, maxUncompressedBytes) {
  const xml = parseDocxDocumentXml(bytes, maxUncompressedBytes);
  const text = extractDocxTextFromXml(xml);
  if (!text) {
    throw createError("KNOWLEDGE_DOCX_EMPTY", "DOCX 文档没有可读取的正文文本");
  }
  return ensureTextContent(text);
}

function pdfExtractionOptions(runtime) {
  return {
    maxInputBytes: Math.max(Number(runtime?.maxKnowledgeBytes) || DEFAULT_MAX_KNOWLEDGE_BYTES, 1),
    maxStreamBytes: PDF_MAX_STREAM_BYTES,
    maxTotalDecompressedBytes: PDF_MAX_TOTAL_DECOMPRESSED_BYTES,
    maxTextChars: PDF_MAX_TEXT_CHARS
  };
}

function unsupportedDocument(source, reason, details = {}) {
  return {
    id: knowledgeId(source, details.index),
    name: String(source?.name || source?.filename || source?.url || source?.path || "知识源"),
    note: String(source?.note || source?.description || ""),
    sourceType: source?.url ? "remote" : "local",
    status: "unsupported",
    text: "",
    error: reason,
    code: "KNOWLEDGE_UNSUPPORTED",
    path: source?.path || "",
    url: source?.url || "",
    filename: String(source?.filename || ""),
    size: 0
  };
}

async function responseBytes(response, maxBytes) {
  const declared = Number(response.headers?.get?.("content-length"));
  if (Number.isFinite(declared) && declared > maxBytes) {
    throw createError("KNOWLEDGE_TOO_LARGE", `知识源超过最大限制 ${maxBytes} 字节`, {
      maxBytes
    });
  }
  if (typeof response.arrayBuffer === "function") {
    const buffer = Buffer.from(await response.arrayBuffer());
    if (buffer.length > maxBytes) {
      throw createError("KNOWLEDGE_TOO_LARGE", `知识源超过最大限制 ${maxBytes} 字节`, {
        maxBytes
      });
    }
    return buffer;
  }
  const text = await response.text();
  const buffer = Buffer.from(text, "utf8");
  if (buffer.length > maxBytes) {
    throw createError("KNOWLEDGE_TOO_LARGE", `知识源超过最大限制 ${maxBytes} 字节`, {
      maxBytes
    });
  }
  return buffer;
}

async function fetchKnowledgeText(initialUrl, runtime, options = {}) {
  let currentUrl = String(initialUrl);
  const maxRedirects = Number.isFinite(Number(options.maxRedirects))
    ? Math.max(0, Number(options.maxRedirects))
    : 3;

  for (let redirect = 0; redirect <= maxRedirects; redirect += 1) {
    const target = await resolveSafeRemoteKnowledgeTarget(currentUrl, runtime);
    const parsed = target.parsed;
    const controller = new AbortController();
    let timedOut = false;
    const timeout = setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, runtime.timeoutMs);
    timeout.unref?.();
    const removeSignal = combineSignals(options.signal, controller);

    try {
      const headers = {
        Accept: "text/plain, text/markdown, application/json, application/yaml, application/pdf, */*;q=0.1",
        "User-Agent": "OrbitDesk/1.0"
      };
      const response = runtime.pinDns &&
          !runtime.allowPrivateKnowledgeHosts &&
          target.addresses.length
        ? await pinnedHttpGet(
            parsed,
            target.addresses,
            controller.signal,
            headers,
            runtime.maxKnowledgeBytes
          )
        : await runtime.fetchImpl(parsed.toString(), {
            method: "GET",
            redirect: "manual",
            signal: controller.signal,
            headers
          });
      const status = Number(response.status || 0);
      if ([301, 302, 303, 307, 308].includes(status)) {
        if (typeof response.body?.cancel === "function") {
          response.body.cancel().catch(() => {});
        }
        if (redirect === maxRedirects) {
          throw createError("KNOWLEDGE_REDIRECT_LIMIT", "知识源重定向次数过多");
        }
        const location = response.headers?.get?.("location");
        if (!location) {
          throw createError("KNOWLEDGE_REDIRECT_INVALID", "知识源重定向缺少目标地址");
        }
        currentUrl = new URL(location, parsed).toString();
        continue;
      }
      if (!response.ok) {
        const body = typeof response.text === "function"
          ? await response.text().catch(() => "")
          : "";
        throw createError(
          "KNOWLEDGE_HTTP",
          errorMessageFromBody(null, body || `知识源请求失败 (${status})`),
          { status }
        );
      }
      const contentType = String(response.headers?.get?.("content-type") || "")
        .toLowerCase()
        .split(";")[0]
        .trim();
      const isHtmlContentType =
        contentType === "text/html" ||
        contentType === "application/xhtml+xml";
      if (contentType &&
          contentType !== "application/octet-stream" &&
          !isHtmlContentType &&
          !SUPPORTED_REMOTE_CONTENT_TYPES.includes(contentType) &&
          !contentType.startsWith("text/")) {
        throw createError("KNOWLEDGE_UNSUPPORTED", `暂不支持的知识源类型: ${contentType}`);
      }
      const bytes = await responseBytes(response, runtime.maxKnowledgeBytes);
      const magicPdf = bytes.length >= 5 &&
        bytes.subarray(0, 5).toString("latin1") === "%PDF-";
      const isPdfResponse = contentType === "application/pdf" ||
        options.expectedPdf === true ||
        (magicPdf && ["", "application/octet-stream"].includes(contentType));
      if (isPdfResponse) {
        const parsedPdf = extractPdfText(bytes, pdfExtractionOptions(runtime));
        const text = ensureTextContent(parsedPdf.text);
        return {
          text,
          size: bytes.length,
          finalUrl: parsed.toString(),
          contentType,
          extracted: true,
          pageCount: parsedPdf.pageCount,
          warnings: parsedPdf.warnings
        };
      }
      const decoded = ensureTextContent(decodeUtf8(bytes));
      const text = isHtmlContentType
        ? ensureTextContent(extractHtmlText(decoded))
        : decoded;
      if (isHtmlContentType && !text) {
        throw createError("KNOWLEDGE_HTML_EMPTY", "HTML 页面没有可读取的正文文本");
      }
      return {
        text,
        size: bytes.length,
        finalUrl: parsed.toString(),
        contentType,
        extracted: isHtmlContentType
      };
    } catch (error) {
      if (error && error.code && String(error.code).startsWith("KNOWLEDGE_")) throw error;
      if (error?.code === "PRIVATE_HOST_REJECTED") throw error;
      if (timedOut) throw createError("KNOWLEDGE_TIMEOUT", "知识源读取超时");
      if (options.signal?.aborted) throw createError("KNOWLEDGE_CANCELLED", "知识源读取已取消");
      throw createError(
        "KNOWLEDGE_NETWORK",
        cleanMessage(error?.message || "无法读取远程知识源")
      );
    } finally {
      clearTimeout(timeout);
      removeSignal();
    }
  }
  throw createError("KNOWLEDGE_REDIRECT_LIMIT", "知识源重定向次数过多");
}

async function inspectKnowledgeSource(sourceInput, runtime, options = {}) {
  const source = typeof sourceInput === "string"
    ? (/^https?:\/\//i.test(sourceInput) ? { url: sourceInput } : { path: sourceInput })
    : sourceInput || {};
  const index = options.index ?? 0;
  const id = knowledgeId(source, index);
  const name = String(source.name || source.filename || source.url || source.path || "知识源");
  const note = String(source.note || source.description || "");

  if (source.url) {
    let parsedUrl;
    try {
      parsedUrl = new URL(String(source.url));
    } catch {
      return {
        id,
        name,
        note,
        sourceType: "remote",
        status: "error",
        text: "",
        url: String(source.url),
        filename: "",
        size: 0,
        error: "知识源地址格式无效",
        code: "KNOWLEDGE_INVALID_URL"
      };
    }
    const extension = extensionFromName(source.name) ||
      extensionFromName(parsedUrl.pathname);
    const isPdf = extension === ".pdf";
    if (!isPdf &&
        (UNSUPPORTED_BINARY_EXTENSIONS.has(extension) ||
         (extension && !SUPPORTED_KNOWLEDGE_EXTENSIONS.has(extension)))) {
      return unsupportedDocument(source, `暂不支持解析 ${extension} 知识源`, { index });
    }
    try {
      const fetched = await fetchKnowledgeText(parsedUrl.toString(), runtime, {
        ...options,
        expectedPdf: isPdf
      });
      return {
        id,
        name,
        note,
        sourceType: "remote",
        status: "ready",
        text: fetched.text,
        url: fetched.finalUrl,
        filename: "",
        size: fetched.size,
        contentType: fetched.contentType,
        extension,
        extracted: Boolean(fetched.extracted),
        pageCount: fetched.pageCount || 0
      };
    } catch (error) {
      const code = error?.code || "KNOWLEDGE_ERROR";
      if (code === "KNOWLEDGE_UNSUPPORTED") {
        return unsupportedDocument(source, error.message, { index });
      }
      return {
        id,
        name,
        note,
        sourceType: "remote",
        status: "error",
        text: "",
        url: parsedUrl.toString(),
        filename: "",
        size: 0,
        error: cleanMessage(error?.message || "读取远程知识源失败"),
        code
      };
    }
  }

  const sourcePath = String(source.path || source.filePath || source.file_path || "");
  if (!sourcePath || sourcePath.includes("\u0000")) {
    return {
      id,
      name,
      note,
      sourceType: "local",
      status: "error",
      text: "",
      path: sourcePath,
      filename: String(source.filename || ""),
      size: 0,
      error: "本地知识源路径无效",
      code: "KNOWLEDGE_INVALID_PATH"
    };
  }
  if (!path.isAbsolute(sourcePath)) {
    return {
      id,
      name,
      note,
      sourceType: "local",
      status: "error",
      text: "",
      path: sourcePath,
      filename: String(source.filename || path.basename(sourcePath)),
      size: 0,
      error: "本地知识源必须使用绝对路径",
      code: "KNOWLEDGE_INVALID_PATH"
    };
  }

  const extension = extensionFromName(source.filename || sourcePath);
  const isDocx = extension === ".docx";
  const isPdf = extension === ".pdf";
  const isHtml = [".html", ".htm", ".xhtml"].includes(extension);
  if (!isDocx && !isPdf &&
      (UNSUPPORTED_BINARY_EXTENSIONS.has(extension) ||
       !SUPPORTED_KNOWLEDGE_EXTENSIONS.has(extension))) {
    return unsupportedDocument(
      { ...source, name, filename: source.filename || path.basename(sourcePath) },
      `暂不支持解析 ${extension || "无扩展名"} 知识源`,
      { index }
    );
  }

  try {
    const realPath = await runtime.fsImpl.realpath(sourcePath);
    const stats = await runtime.fsImpl.stat(realPath);
    if (!stats.isFile()) {
      return {
        ...unsupportedDocument(source, "知识源不是普通文件", { index }),
        path: realPath,
        filename: path.basename(realPath)
      };
    }
    if (stats.size > runtime.maxKnowledgeBytes) {
      return {
        id,
        name,
        note,
        sourceType: "local",
        status: "error",
        text: "",
        path: realPath,
        filename: path.basename(realPath),
        size: stats.size,
        error: `知识源超过最大限制 ${runtime.maxKnowledgeBytes} 字节`,
        code: "KNOWLEDGE_TOO_LARGE"
      };
    }
    const bytes = await runtime.fsImpl.readFile(realPath);
    const parsedPdf = isPdf
      ? extractPdfText(bytes, pdfExtractionOptions(runtime))
      : null;
    const text = isDocx
      ? extractDocxText(bytes, Math.min(
          DOCX_MAX_UNCOMPRESSED_BYTES,
          Math.max(runtime.maxKnowledgeBytes, 1)
        ))
      : isPdf
        ? ensureTextContent(parsedPdf.text)
        : isHtml
          ? ensureTextContent(extractHtmlText(
              ensureTextContent(decodeUtf8(bytes))
            ))
          : ensureTextContent(decodeUtf8(bytes));
    if (isHtml && !text) {
      throw createError("KNOWLEDGE_HTML_EMPTY", "HTML 文档没有可读取的正文文本");
    }
    return {
      id,
      name,
      note,
      sourceType: "local",
      status: "ready",
      text,
      path: realPath,
      filename: path.basename(realPath),
      size: bytes.length,
      extension,
      extracted: isDocx || isPdf || isHtml,
      pageCount: parsedPdf?.pageCount || 0
    };
  } catch (error) {
    if (error?.code === "KNOWLEDGE_BINARY") {
      return unsupportedDocument(
        { ...source, name, filename: source.filename || path.basename(sourcePath) },
        error.message,
        { index }
      );
    }
    if (error?.code === "KNOWLEDGE_UNSUPPORTED") {
      return unsupportedDocument(
        { ...source, name, filename: source.filename || path.basename(sourcePath) },
        error.message,
        { index }
      );
    }
    return {
      id,
      name,
      note,
      sourceType: "local",
      status: "error",
      text: "",
      path: sourcePath,
      filename: String(source.filename || path.basename(sourcePath)),
      size: 0,
      error: cleanMessage(error?.message || "读取本地知识源失败"),
      code: error?.code || "KNOWLEDGE_READ_ERROR"
    };
  }
}

function isHanCode(codePoint) {
  return (
    (codePoint >= 0x3400 && codePoint <= 0x4dbf) ||
    (codePoint >= 0x4e00 && codePoint <= 0x9fff) ||
    (codePoint >= 0xf900 && codePoint <= 0xfaff)
  );
}

function tokenize(text) {
  const normalized = String(text || "")
    .normalize("NFKC")
    .toLowerCase();
  const tokens = [];
  let index = 0;
  while (index < normalized.length) {
    const codePoint = normalized.codePointAt(index);
    if (isHanCode(codePoint)) {
      let end = index;
      while (end < normalized.length && isHanCode(normalized.codePointAt(end))) {
        end += 1;
      }
      const run = normalized.slice(index, end);
      const chars = Array.from(run);
      if (chars.length === 1) {
        tokens.push(chars[0]);
      } else {
        for (let cursor = 0; cursor < chars.length - 1; cursor += 1) {
          tokens.push(`${chars[cursor]}${chars[cursor + 1]}`);
        }
      }
      index = end;
      continue;
    }
    if (/[A-Za-z0-9_]/.test(normalized[index])) {
      let end = index;
      while (end < normalized.length && /[A-Za-z0-9_.-]/.test(normalized[end])) {
        end += 1;
      }
      const token = normalized.slice(index, end).replace(/^[._-]+|[._-]+$/g, "");
      if (token) tokens.push(token);
      index = end;
      continue;
    }
    index += 1;
  }
  return tokens;
}

function termFrequency(tokens) {
  const counts = new Map();
  for (const token of tokens) {
    counts.set(token, (counts.get(token) || 0) + 1);
  }
  return counts;
}

function createSnippet(text, tokens, maxLength = 260) {
  const normalizedText = String(text || "").replace(/\s+/g, " ").trim();
  if (normalizedText.length <= maxLength) return normalizedText;
  const lower = normalizedText.toLowerCase();
  let matchIndex = -1;
  for (const token of tokens) {
    const index = lower.indexOf(token);
    if (index >= 0 && (matchIndex < 0 || index < matchIndex)) {
      matchIndex = index;
    }
  }
  const context = Math.floor(maxLength * 0.3);
  const start = matchIndex < 0 ? 0 : Math.max(0, matchIndex - context);
  const end = Math.min(normalizedText.length, start + maxLength);
  return `${start > 0 ? "…" : ""}${normalizedText.slice(start, end)}${end < normalizedText.length ? "…" : ""}`;
}

function rankKnowledgeDocuments(documentsInput, query, options = {}) {
  const documents = Array.isArray(documentsInput)
    ? documentsInput
    : Array.isArray(documentsInput?.documents)
      ? documentsInput.documents
      : [];
  const queryText = String(query || "").trim();
  const queryTokensRaw = tokenize(queryText);
  const queryTokenCounts = termFrequency(queryTokensRaw);
  const queryTokens = [...queryTokenCounts.keys()];
  const maxResults = Number.isFinite(Number(options.maxResults))
    ? Math.max(1, Number(options.maxResults))
    : 10;
  const minScore = Number.isFinite(Number(options.minScore))
    ? Number(options.minScore)
    : 0.001;
  const skipped = [];
  const searchable = [];

  documents.forEach((document) => {
    if (!document || document.status !== "ready" || typeof document.text !== "string") {
      skipped.push({
        id: document?.id,
        name: document?.name,
        status: document?.status || "error",
        error: document?.error || ""
      });
      return;
    }
    const bodyTokens = tokenize(document.text);
    const titleTokens = tokenize(`${document.name || ""} ${document.note || ""}`);
    searchable.push({
      document,
      bodyTokens,
      bodyCounts: termFrequency(bodyTokens),
      titleCounts: termFrequency(titleTokens),
      normalizedBody: String(document.text).normalize("NFKC").toLowerCase(),
      normalizedTitle: `${document.name || ""} ${document.note || ""}`.normalize("NFKC").toLowerCase()
    });
  });

  if (!queryTokens.length || !searchable.length) {
    return {
      query: queryText,
      tokens: queryTokens,
      results: [],
      scanned: searchable.length,
      skipped
    };
  }

  const documentFrequency = new Map();
  for (const token of queryTokens) {
    let count = 0;
    for (const entry of searchable) {
      if (entry.bodyCounts.has(token) || entry.titleCounts.has(token)) count += 1;
    }
    documentFrequency.set(token, count);
  }

  const normalizedQuery = queryText.normalize("NFKC").toLowerCase();
  const results = [];
  for (const entry of searchable) {
    let score = 0;
    const matchedTokens = [];
    for (const token of queryTokens) {
      const bodyCount = entry.bodyCounts.get(token) || 0;
      const titleCount = entry.titleCounts.get(token) || 0;
      if (!bodyCount && !titleCount) continue;
      matchedTokens.push(token);
      const df = documentFrequency.get(token) || 0;
      const idf = Math.log((searchable.length + 1) / (df + 1)) + 1;
      const bodyFrequency = bodyCount / Math.max(1, entry.bodyTokens.length);
      const titleFrequency = titleCount / Math.max(1, entry.titleCounts.size + 1);
      const queryWeight = Math.sqrt(queryTokenCounts.get(token) || 1);
      score += ((bodyFrequency * 36 + titleFrequency * 2.5) * idf) * queryWeight;
    }
    if (!matchedTokens.length) continue;
    const coverage = matchedTokens.length / queryTokens.length;
    score *= 0.6 + coverage * 0.8;
    if (normalizedQuery.length >= 2 &&
        (entry.normalizedBody.includes(normalizedQuery) ||
         entry.normalizedTitle.includes(normalizedQuery))) {
      score += 2.5 + normalizedQuery.length * 0.02;
    }
    if (score <= minScore) continue;
    results.push({
      id: entry.document.id,
      name: entry.document.name,
      sourceType: entry.document.sourceType || "",
      path: entry.document.path || "",
      url: entry.document.url || "",
      score: Number(score.toFixed(6)),
      coverage: Number(coverage.toFixed(4)),
      matchedTokens,
      snippet: createSnippet(
        entry.document.text,
        matchedTokens,
        Number.isFinite(Number(options.snippetLength))
          ? Math.max(80, Number(options.snippetLength))
          : 260
      ),
      note: entry.document.note || ""
    });
  }

  results.sort((left, right) => {
    if (right.score !== left.score) return right.score - left.score;
    return String(left.name || "").localeCompare(String(right.name || ""));
  });

  return {
    query: queryText,
    tokens: queryTokens,
    results: results.slice(0, maxResults),
    scanned: searchable.length,
    skipped
  };
}

function createAiBackend(options = {}) {
  const defaults = {
    fetchImpl: options.fetchImpl || (
      typeof globalThis.fetch === "function"
        ? globalThis.fetch.bind(globalThis)
        : null
    ),
    pinDns: options.pinDns !== undefined ? Boolean(options.pinDns) : !options.fetchImpl,
    lookupImpl: options.lookupImpl || null,
    fsImpl: options.fsImpl || fs.promises,
    timeoutMs: Number.isFinite(Number(options.timeoutMs))
      ? Math.max(1, Number(options.timeoutMs))
      : DEFAULT_TIMEOUT_MS,
    maxResponseBytes: Number.isFinite(Number(options.maxResponseBytes))
      ? Math.max(1, Number(options.maxResponseBytes))
      : DEFAULT_MAX_RESPONSE_BYTES,
    maxKnowledgeBytes: Number.isFinite(Number(options.maxKnowledgeBytes))
      ? Math.max(1, Number(options.maxKnowledgeBytes))
      : DEFAULT_MAX_KNOWLEDGE_BYTES,
    allowPrivateKnowledgeHosts: Boolean(options.allowPrivateKnowledgeHosts)
  };

  async function listModels(provider, callOptions = {}) {
    const runtime = resolveRuntimeOptions(defaults, callOptions);
    const base = providerEndpoint(provider, callOptions);
    const apiKey = providerApiKey(provider, callOptions);
    const data = await requestJson({
      fetchImpl: runtime.fetchImpl,
      url: endpointUrl(base, "models"),
      method: "GET",
      apiKey,
      timeoutMs: runtime.timeoutMs,
      signal: callOptions.signal,
      maxResponseBytes: runtime.maxResponseBytes,
      lookupImpl: runtime.lookupImpl
    });
    const parsed = parseModelRows(data);
    return {
      models: parsed.models,
      details: parsed.details,
      raw: data
    };
  }

  function prepareChatRequest(provider, messages, callOptions = {}, stream = false) {
    const runtime = resolveRuntimeOptions(defaults, callOptions);
    const base = providerEndpoint(provider, callOptions);
    const apiKey = providerApiKey(provider, callOptions);
    const model = providerModel(provider, callOptions);
    if (!model) {
      throw createError("AI_CONFIG", "未配置模型 ID");
    }
    const normalizedMessages = normalizeMessages(messages);
    const payload = {
      ...(callOptions.push && typeof callOptions.push === "object"
        ? callOptions.push
        : {}),
      ...(callOptions.extra && typeof callOptions.extra === "object"
        ? callOptions.extra
        : {})
    };
    payload.model = model;
    payload.messages = normalizedMessages;
    payload.stream = Boolean(stream);

    const optionMap = {
      temperature: "temperature",
      maxTokens: "max_tokens",
      max_tokens: "max_tokens",
      maxCompletionTokens: "max_completion_tokens",
      max_completion_tokens: "max_completion_tokens",
      topP: "top_p",
      top_p: "top_p",
      stop: "stop",
      presencePenalty: "presence_penalty",
      presence_penalty: "presence_penalty",
      frequencyPenalty: "frequency_penalty",
      frequency_penalty: "frequency_penalty",
      seed: "seed",
      responseFormat: "response_format",
      response_format: "response_format",
      tools: "tools",
      toolChoice: "tool_choice",
      tool_choice: "tool_choice",
      parallelToolCalls: "parallel_tool_calls",
      parallel_tool_calls: "parallel_tool_calls",
      reasoningEffort: "reasoning_effort",
      reasoning_effort: "reasoning_effort",
      user: "user"
    };
    for (const [sourceKey, targetKey] of Object.entries(optionMap)) {
      if (callOptions[sourceKey] !== undefined && callOptions[sourceKey] !== null) {
        if (targetKey === "tools" &&
            Array.isArray(callOptions[sourceKey]) &&
            callOptions[sourceKey].length === 0) {
          continue;
        }
        payload[targetKey] = callOptions[sourceKey];
      }
    }
    return {
      runtime,
      apiKey,
      model,
      payload,
      url: endpointUrl(base, "chat/completions")
    };
  }

  async function chat(provider, messages, callOptions = {}) {
    const request = prepareChatRequest(provider, messages, callOptions, false);
    const data = await requestJson({
      fetchImpl: request.runtime.fetchImpl,
      url: request.url,
      method: "POST",
      apiKey: request.apiKey,
      payload: request.payload,
      timeoutMs: request.runtime.timeoutMs,
      signal: callOptions.signal,
      maxResponseBytes: request.runtime.maxResponseBytes,
      lookupImpl: request.runtime.lookupImpl
    });
    const content = extractResponseText(data);
    const choice = data.choices?.[0] || {};
    return {
      content,
      reasoning: extractReasoningText(data),
      usage: normalizeUsage(data.usage),
      model: String(data.model || request.model),
      finishReason: choice.finish_reason ?? null,
      toolCalls: Array.isArray(choice.message?.tool_calls)
        ? choice.message.tool_calls
        : [],
      raw: data
    };
  }

  async function streamChat(provider, messages, callOptions = {}) {
    const request = prepareChatRequest(provider, messages, callOptions, true);
    return requestEventStream({
      fetchImpl: request.runtime.fetchImpl,
      url: request.url,
      apiKey: request.apiKey,
      payload: request.payload,
      timeoutMs: request.runtime.timeoutMs,
      signal: callOptions.signal,
      maxResponseBytes: request.runtime.maxResponseBytes,
      lookupImpl: request.runtime.lookupImpl,
      onDelta: callOptions.onDelta
    });
  }

  async function complete(provider, prompt, callOptions = {}) {
    const messages = [];
    if (callOptions.system) {
      messages.push({ role: "system", content: String(callOptions.system) });
    }
    messages.push({
      role: "user",
      content: typeof prompt === "string" ? prompt : prompt?.content ?? ""
    });
    return chat(provider, messages, callOptions);
  }

  async function probeProvider(provider, callOptions = {}) {
    const runtime = resolveRuntimeOptions(defaults, callOptions);
    const mode = String(callOptions.probe || callOptions.mode || "auto").toLowerCase();
    const model = providerModel(provider, callOptions);

    if (mode !== "chat") {
      try {
        const result = await listModels(provider, callOptions);
        return {
          available: true,
          message: "连接成功",
          models: result.models,
          mode: "models"
        };
      } catch (error) {
        const canFallback = mode === "auto" &&
          model &&
          error.code === "AI_HTTP" &&
          [404, 405, 501].includes(Number(error.status));
        if (!canFallback) {
          return {
            available: false,
            message: cleanMessage(error?.message || "连接失败"),
            errorCode: error?.code || "AI_NETWORK",
            status: error?.status
          };
        }
      }
    }

    if (!model) {
      return {
        available: false,
        message: "模型服务未提供可用模型，且未配置模型 ID",
        errorCode: "AI_CONFIG"
      };
    }

    try {
      await chat(
        provider,
        [{ role: "user", content: "Reply with OK only." }],
        {
          ...callOptions,
          model,
          maxTokens: 1,
          temperature: 0,
          push: {
            ...(callOptions.push || {}),
            stream: false
          }
        }
      );
      return {
        available: true,
        message: "连接成功",
        models: [model],
        mode: "chat"
      };
    } catch (error) {
      return {
        available: false,
        message: cleanMessage(error?.message || "连接失败", providerApiKey(provider, callOptions)),
        errorCode: error?.code || "AI_NETWORK",
        status: error?.status
      };
    }
  }

  async function testProvider(provider, callOptions = {}) {
    const result = await probeProvider(provider, callOptions);
    if (!result.available) {
      return {
        available: false,
        message: result.message
      };
    }
    return result;
  }

  async function inspectSource(source, callOptions = {}) {
    const runtime = resolveRuntimeOptions(defaults, callOptions);
    return inspectKnowledgeSource(source, runtime, callOptions);
  }

  async function buildKnowledgeIndex(sources, callOptions = {}) {
    const runtime = resolveRuntimeOptions(defaults, callOptions);
    const list = Array.isArray(sources) ? sources : [];
    const documents = [];
    for (let index = 0; index < list.length; index += 1) {
      const source = list[index];
      if (isLoadedKnowledgeDocument(source)) {
        documents.push({ ...source });
        continue;
      }
      documents.push(
        await inspectKnowledgeSource(source, runtime, {
          ...callOptions,
          index
        })
      );
    }
    return {
      documents,
      ready: documents.filter((item) => item.status === "ready"),
      skipped: documents.filter((item) => item.status !== "ready"),
      generatedAt: new Date().toISOString()
    };
  }

  async function searchKnowledge(input, query, callOptions = {}) {
    const runtime = resolveRuntimeOptions(defaults, callOptions);
    let documents;
    if (Array.isArray(input) && input.every(isLoadedKnowledgeDocument)) {
      documents = input;
    } else if (input && Array.isArray(input.documents) &&
               input.documents.every((item) => item && typeof item.status === "string")) {
      documents = input.documents;
    } else {
      const index = await buildKnowledgeIndex(input, callOptions);
      documents = index.documents;
    }
    return rankKnowledgeDocuments(documents, query, {
      ...callOptions,
      runtime
    });
  }

  return {
    defaults: { ...defaults },
    normalizeEndpoint,
    assertSafeRemoteKnowledgeUrl: (url, callOptions = {}) =>
      assertSafeRemoteKnowledgeUrl(url, resolveRuntimeOptions(defaults, callOptions)),
    listModels,
    getModels: listModels,
    chat,
    streamChat,
    complete,
    testProvider,
    probeProvider,
    inspectKnowledgeSource: inspectSource,
    loadKnowledge: inspectSource,
    buildKnowledgeIndex,
    searchKnowledge
  };
}

const defaultBackend = createAiBackend();

module.exports = {
  createAiBackend,
  AGENT_TOOL_CATALOG,
  CUSTOM_TOOL_LIMIT,
  CUSTOM_TOOL_PARAMETER_LIMIT,
  CUSTOM_TOOL_TEMPLATE_MAX_CHARS,
  CUSTOM_TOOL_PARAMETER_TYPES,
  normalizeToolPolicy,
  toolPolicyLabel,
  agentToolDefinition,
  buildAgentToolSchema,
  buildCustomToolSchema,
  normalizeCustomToolDefinition,
  normalizeCustomToolCatalog,
  customToolPolicy,
  validateCustomToolArguments,
  renderCustomToolCommand,
  decorateToolCalls,
  normalizeEndpoint,
  endpointUrl,
  isLoopbackHost,
  isPrivateAddress,
  pinnedHttpGet,
  createPinnedLookup,
  assertSafeRemoteKnowledgeUrl,
  tokenize,
  rankKnowledgeDocuments,
  extractResponseText,
  extractReasoningText,
  extractDocxText,
  DOCX_MAX_UNCOMPRESSED_BYTES,
  parseModelRows,
  errorMessageFromBody,
  listModels: (provider, options = {}) => defaultBackend.listModels(provider, options),
  getModels: (provider, options = {}) => defaultBackend.listModels(provider, options),
  chat: (provider, messages, options = {}) => defaultBackend.chat(provider, messages, options),
  streamChat: (provider, messages, options = {}) => defaultBackend.streamChat(provider, messages, options),
  complete: (provider, prompt, options = {}) => defaultBackend.complete(provider, prompt, options),
  testProvider: (provider, options = {}) => defaultBackend.testProvider(provider, options),
  probeProvider: (provider, options = {}) => defaultBackend.probeProvider(provider, options),
  inspectKnowledgeSource: (source, options = {}) => defaultBackend.inspectKnowledgeSource(source, options),
  buildKnowledgeIndex: (sources, options = {}) => defaultBackend.buildKnowledgeIndex(sources, options),
  searchKnowledge: (input, query, options = {}) => defaultBackend.searchKnowledge(input, query, options)
};
