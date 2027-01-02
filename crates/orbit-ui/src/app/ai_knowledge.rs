use super::*;
use orbit_ai::{
    CustomToolRegistry, CustomToolTemplate, KnowledgeBase, KnowledgeSearchHit,
    MAX_KNOWLEDGE_RESULTS, ToolApprovalScope, ToolAuditAction, ToolAuditEvent, ToolAuditLog,
    ToolRisk, export_tool_audit_csv, export_tool_audit_json, export_tool_audit_markdown,
};

const AI_KNOWLEDGE_SEARCH_RESULTS: usize = 8;
const AI_DEMO_TOOL_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "pattern": {
      "type": "string",
      "description": "要搜索的日志关键词",
      "maxLength": 128
    }
  },
  "required": ["pattern"],
  "additionalProperties": false
}"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AiTab {
    Chat,
    Knowledge,
    Tools,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AiAuditExportFormat {
    Json,
    Csv,
    Markdown,
}

pub(crate) struct AiKnowledgeState {
    pub(super) base: KnowledgeBase,
    pub(super) import_path_input: Option<Entity<InputState>>,
    pub(super) import_name_input: Option<Entity<InputState>>,
    pub(super) paste_input: Option<Entity<TextareaState>>,
    pub(super) search_input: Option<Entity<InputState>>,
    pub(super) search_query: String,
    pub(super) results: Vec<KnowledgeSearchHit>,
    pub(super) error: Option<String>,
    pub(super) notice: Option<String>,
}

impl AiKnowledgeState {
    pub(super) fn empty() -> Self {
        Self {
            base: KnowledgeBase::new(),
            import_path_input: None,
            import_name_input: None,
            paste_input: None,
            search_input: None,
            search_query: String::new(),
            results: Vec::new(),
            error: None,
            notice: None,
        }
    }

    pub(super) fn preview() -> Self {
        let mut state = Self::empty();
        let _ = state.base.import_text(
            "demo-database.md",
            Some("数据库巡检手册"),
            "# PostgreSQL 巡检\n\n当复制延迟升高时，先检查主库 WAL 归档与从库 IO；重启数据库前必须确认备份和主从切换窗口。",
        );
        let _ = state.base.import_text(
            "demo-network.html",
            Some("网络排障"),
            "<h1>网络排障</h1><p>先确认 DNS 解析与默认路由，再检查防火墙规则和监听端口。</p><script>alert('demo')</script>",
        );
        state.notice = Some("预览模式：演示文档仅保存在当前进程，不读取磁盘或网络。".to_owned());
        state
    }
}

pub(super) struct AiCustomToolForm {
    pub(super) editing_id: Option<String>,
    pub(super) id_input: Entity<InputState>,
    pub(super) name_input: Entity<InputState>,
    pub(super) description_input: Entity<InputState>,
    pub(super) schema_input: Entity<TextareaState>,
    pub(super) template_input: Entity<InputState>,
    pub(super) output_limit_input: Entity<InputState>,
    pub(super) timeout_input: Entity<InputState>,
    pub(super) risk: ToolRisk,
    pub(super) force_approval: bool,
    pub(super) error: Option<String>,
}

pub(crate) struct AiCustomToolsState {
    pub(super) registry: CustomToolRegistry,
    pub(super) audit: ToolAuditLog,
    pub(super) json_input: Option<Entity<TextareaState>>,
    pub(super) audit_output_input: Option<Entity<TextareaState>>,
    pub(super) form: Option<AiCustomToolForm>,
    pub(super) synced_tool_audit_count: usize,
    pub(super) error: Option<String>,
    pub(super) notice: Option<String>,
}

impl AiCustomToolsState {
    pub(super) fn empty() -> Self {
        Self {
            registry: CustomToolRegistry::new(),
            audit: ToolAuditLog::new(),
            json_input: None,
            audit_output_input: None,
            form: None,
            synced_tool_audit_count: 0,
            error: None,
            notice: None,
        }
    }

    pub(super) fn preview() -> Self {
        let mut state = Self::empty();
        let schema = serde_json::from_str(AI_DEMO_TOOL_SCHEMA)
            .unwrap_or_else(|_| serde_json::json!({"type":"object","properties":{}}));
        if let Ok(template) = CustomToolTemplate::new(
            "grep_logs",
            "日志关键词检索",
            "在本机日志中搜索关键词；不会自动执行，需明确批准。",
            schema,
            "grep -n {{pattern}} /var/log/app.log",
        )
        .and_then(|template| template.with_output_limit(2_048))
        .and_then(|template| template.with_timeout_secs(15))
        {
            let _ = state.registry.upsert(template);
        }
        let _ = state.audit.append(ToolAuditEvent {
            sequence: 1,
            timestamp_ms: 1_700_000_000_000,
            call_id: Some("preview-approved-call".to_owned()),
            tool_name: Some("grep_logs".to_owned()),
            risk: Some(ToolRisk::Medium),
            action: ToolAuditAction::Approved,
            scope: Some(ToolApprovalScope::Once),
        });
        state.notice =
            Some("预览模式：工具模板与审计仅保存在当前进程，不读写磁盘或网络。".to_owned());
        state
    }
}

impl OrbitShell {
    pub(super) fn ensure_ai_knowledge_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ai.knowledge.import_path_input.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder("安全绝对路径，例如 /Users/me/runbook.md")
            });
            self.ai.knowledge.import_path_input = Some(input);
        }
        if self.ai.knowledge.import_name_input.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("粘贴文档名，例如 notes.md"));
            self.ai.knowledge.import_name_input = Some(input);
        }
        if self.ai.knowledge.paste_input.is_none() {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder("粘贴 txt / Markdown / HTML 文本，导入后仅在本地索引…")
                    .rows(5)
            });
            self.ai.knowledge.paste_input = Some(input);
        }
        if self.ai.knowledge.search_input.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("搜索知识库，例如 复制延迟"));
            self.ai.knowledge.search_input = Some(input);
        }
    }

    pub(super) fn ensure_ai_custom_tool_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ai.custom_tools.json_input.is_none() {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder("在此粘贴工具模板 JSON，或点击「导出 JSON」查看当前模板…")
                    .rows(7)
            });
            self.ai.custom_tools.json_input = Some(input);
        }
        if self.ai.custom_tools.audit_output_input.is_none() {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder("审计导出结果会显示在这里，同时复制到剪贴板…")
                    .rows(7)
            });
            self.ai.custom_tools.audit_output_input = Some(input);
        }
    }

    pub(super) fn set_ai_tab(&mut self, tab: AiTab, cx: &mut Context<Self>) {
        self.ai.tab = tab;
        cx.notify();
    }

    pub(super) fn toggle_ai_knowledge_context(&mut self, cx: &mut Context<Self>) {
        if self.ai.streaming {
            return;
        }
        self.ai.knowledge_enabled = !self.ai.knowledge_enabled;
        cx.notify();
    }

    pub(super) fn import_ai_knowledge_from_path(&mut self, cx: &mut Context<Self>) {
        let path = self
            .ai
            .knowledge
            .import_path_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if path.is_empty() {
            self.ai.knowledge.error = Some("请输入绝对文件路径".to_owned());
            self.ai.knowledge.notice = None;
            cx.notify();
            return;
        }
        if self.ai.preview {
            self.ai.knowledge.error = Some("预览模式不读取本地文件；请使用粘贴文本导入".to_owned());
            self.ai.knowledge.notice = None;
            cx.notify();
            return;
        }
        let result = self.ai.knowledge.base.import_file(&path);
        self.finish_ai_knowledge_import(result, cx);
    }

    pub(super) fn import_ai_knowledge_from_paste(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .ai
            .knowledge
            .import_name_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        let body = self
            .ai
            .knowledge
            .paste_input
            .as_ref()
            .map(|input| input.read(cx).value().to_owned())
            .unwrap_or_default();
        if name.is_empty() {
            self.ai.knowledge.error = Some("请输入带 .txt / .md / .html 后缀的文档名".to_owned());
            self.ai.knowledge.notice = None;
            cx.notify();
            return;
        }
        if body.trim().is_empty() {
            self.ai.knowledge.error = Some("请粘贴文档正文".to_owned());
            self.ai.knowledge.notice = None;
            cx.notify();
            return;
        }
        let result = self.ai.knowledge.base.import_text(&name, None, &body);
        let success = result.is_ok();
        self.finish_ai_knowledge_import(result, cx);
        if success {
            if let Some(input) = &self.ai.knowledge.paste_input {
                input.update(cx, |state, cx| state.set_value("", window, cx));
            }
            if let Some(input) = &self.ai.knowledge.import_name_input {
                input.update(cx, |state, cx| state.set_value("", window, cx));
            }
            cx.notify();
        }
    }

    fn finish_ai_knowledge_import(
        &mut self,
        result: orbit_ai::AiResult<orbit_ai::KnowledgeUpsert>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(import) => {
                let message = if import.deduplicated {
                    format!("内容已存在，复用文档并关联 {} 个分块", import.chunk_count)
                } else if import.updated {
                    format!("文档已更新并重建索引 · {} 个分块", import.chunk_count)
                } else {
                    format!("文档已导入并建立索引 · {} 个分块", import.chunk_count)
                };
                self.ai.knowledge.results.clear();
                self.ai.knowledge.search_query.clear();
                self.ai.knowledge.error = None;
                self.ai.knowledge.notice = Some(message);
                self.persist_ai_knowledge_now();
            }
            Err(error) => {
                self.ai.knowledge.error = Some(format!("导入知识库失败：{error}"));
                self.ai.knowledge.notice = None;
            }
        }
        cx.notify();
    }

    pub(super) fn delete_ai_knowledge_document(
        &mut self,
        document_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.ai.knowledge.base.remove_document(&document_id) {
            self.ai
                .knowledge
                .results
                .retain(|hit| hit.document_id != document_id);
            self.ai.knowledge.error = None;
            self.ai.knowledge.notice = Some("文档及其索引已删除".to_owned());
            self.persist_ai_knowledge_now();
        }
        cx.notify();
    }

    pub(super) fn clear_ai_knowledge(&mut self, cx: &mut Context<Self>) {
        self.ai.knowledge.base.clear();
        self.ai.knowledge.results.clear();
        self.ai.knowledge.search_query.clear();
        self.ai.knowledge.error = None;
        self.ai.knowledge.notice = Some("知识库已清空".to_owned());
        self.persist_ai_knowledge_now();
        cx.notify();
    }

    pub(super) fn rebuild_ai_knowledge_index(&mut self, cx: &mut Context<Self>) {
        match self.ai.knowledge.base.rebuild_index() {
            Ok(chunks) => {
                self.ai.knowledge.error = None;
                self.ai.knowledge.notice = Some(format!("索引已重建 · {chunks} 个分块"));
                self.persist_ai_knowledge_now();
            }
            Err(error) => {
                self.ai.knowledge.error = Some(format!("重建知识库索引失败：{error}"));
                self.ai.knowledge.notice = None;
            }
        }
        cx.notify();
    }

    pub(super) fn search_ai_knowledge(&mut self, cx: &mut Context<Self>) {
        let query = self
            .ai
            .knowledge
            .search_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if query.is_empty() {
            self.ai.knowledge.error = Some("请输入知识库检索词".to_owned());
            self.ai.knowledge.notice = None;
            cx.notify();
            return;
        }
        match self
            .ai
            .knowledge
            .base
            .search(&query, AI_KNOWLEDGE_SEARCH_RESULTS)
        {
            Ok(results) => {
                let count = results.len();
                self.ai.knowledge.search_query = query;
                self.ai.knowledge.results = results;
                self.ai.knowledge.error = None;
                self.ai.knowledge.notice = Some(if count == 0 {
                    format!("未检索到相关片段（最多返回 {MAX_KNOWLEDGE_RESULTS} 条）")
                } else {
                    format!("检索到 {count} 条可引用片段")
                });
            }
            Err(error) => {
                self.ai.knowledge.error = Some(format!("检索知识库失败：{error}"));
                self.ai.knowledge.notice = None;
            }
        }
        cx.notify();
    }

    fn persist_ai_knowledge_now(&mut self) {
        if self.ai.preview {
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        if let Err(error) = runtime.save_ai_knowledge_blocking(&self.ai.knowledge.base) {
            self.ai.knowledge.error = Some(format!(
                "知识库已保留在当前进程，但写入加密存储失败 ({}): {error}",
                error.code()
            ));
        }
    }

    pub(super) fn open_ai_custom_tool_form(
        &mut self,
        editing_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = editing_id
            .as_deref()
            .and_then(|id| self.ai.custom_tools.registry.get(id))
            .cloned();
        let id_value = existing
            .as_ref()
            .map(|tool| tool.id.clone())
            .unwrap_or_default();
        let name_value = existing
            .as_ref()
            .map(|tool| tool.name.clone())
            .unwrap_or_default();
        let description_value = existing
            .as_ref()
            .map(|tool| tool.description.clone())
            .unwrap_or_default();
        let schema_value = existing
            .as_ref()
            .map(|tool| {
                serde_json::to_string_pretty(&tool.parameters)
                    .unwrap_or_else(|_| AI_DEMO_TOOL_SCHEMA.to_owned())
            })
            .unwrap_or_else(|| AI_DEMO_TOOL_SCHEMA.to_owned());
        let template_value = existing
            .as_ref()
            .map(|tool| tool.command_template.clone())
            .unwrap_or_default();
        let output_value = existing
            .as_ref()
            .map(|tool| tool.output_limit_chars.to_string())
            .unwrap_or_else(|| "64000".to_owned());
        let timeout_value = existing
            .as_ref()
            .map(|tool| tool.timeout_secs.to_string())
            .unwrap_or_else(|| "30".to_owned());

        let id_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("唯一 ID，例如 grep_logs"));
        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("工具名称，例如 日志检索"));
        let description_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("说明何时使用以及风险"));
        let schema_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("参数 JSON Schema（仅支持基础类型子集）")
                .rows(8)
        });
        let template_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("POSIX 命令模板，例如 grep {{pattern}} /tmp/a.log")
        });
        let output_limit_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("输出上限字符，256–1000000"));
        let timeout_input = cx.new(|cx| InputState::new(window, cx).placeholder("超时秒数，1–300"));
        id_input.update(cx, |state, cx| state.set_value(id_value, window, cx));
        name_input.update(cx, |state, cx| state.set_value(name_value, window, cx));
        description_input.update(cx, |state, cx| {
            state.set_value(description_value, window, cx)
        });
        schema_input.update(cx, |state, cx| state.set_value(schema_value, window, cx));
        template_input.update(cx, |state, cx| state.set_value(template_value, window, cx));
        output_limit_input.update(cx, |state, cx| state.set_value(output_value, window, cx));
        timeout_input.update(cx, |state, cx| state.set_value(timeout_value, window, cx));
        self.ai.custom_tools.form = Some(AiCustomToolForm {
            editing_id,
            id_input,
            name_input,
            description_input,
            schema_input,
            template_input,
            output_limit_input,
            timeout_input,
            risk: existing
                .as_ref()
                .map(|tool| tool.risk)
                .unwrap_or(ToolRisk::Medium),
            force_approval: existing
                .as_ref()
                .map(|tool| tool.force_approval)
                .unwrap_or(true),
            error: None,
        });
        self.ai.custom_tools.error = None;
        self.ai.custom_tools.notice = None;
        cx.notify();
    }

    pub(super) fn cancel_ai_custom_tool_form(&mut self, cx: &mut Context<Self>) {
        self.ai.custom_tools.form = None;
        self.ai.custom_tools.error = None;
        cx.notify();
    }

    pub(super) fn set_ai_custom_tool_risk(&mut self, risk: ToolRisk, cx: &mut Context<Self>) {
        if let Some(form) = self.ai.custom_tools.form.as_mut() {
            form.risk = risk;
            if risk == ToolRisk::High {
                form.force_approval = true;
            }
            form.error = None;
        }
        cx.notify();
    }

    pub(super) fn toggle_ai_custom_tool_force_approval(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.ai.custom_tools.form.as_mut() {
            if form.risk == ToolRisk::High {
                form.force_approval = true;
            } else {
                form.force_approval = !form.force_approval;
            }
            form.error = None;
        }
        cx.notify();
    }

    pub(super) fn save_ai_custom_tool_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.ai.custom_tools.form.as_ref() else {
            return;
        };
        let editing_id = form.editing_id.clone();
        let id = editing_id
            .clone()
            .unwrap_or_else(|| form.id_input.read(cx).value().trim().to_owned());
        let name = form.name_input.read(cx).value().trim().to_owned();
        let description = form.description_input.read(cx).value().trim().to_owned();
        let schema_text = form.schema_input.read(cx).value().to_owned();
        let template_text = form.template_input.read(cx).value().trim().to_owned();
        let output_text = form.output_limit_input.read(cx).value().trim().to_owned();
        let timeout_text = form.timeout_input.read(cx).value().trim().to_owned();
        let risk = form.risk;
        let force_approval = form.force_approval;

        let build = (|| -> Result<CustomToolTemplate, String> {
            if id.is_empty() {
                return Err("工具 ID 不能为空".to_owned());
            }
            if name.is_empty() {
                return Err("工具名称不能为空".to_owned());
            }
            if description.is_empty() {
                return Err("工具说明不能为空".to_owned());
            }
            let parameters: serde_json::Value = serde_json::from_str(&schema_text)
                .map_err(|error| format!("参数 schema 不是有效 JSON：{error}"))?;
            let output_limit = output_text
                .parse::<usize>()
                .map_err(|_| "输出上限必须是整数".to_owned())?;
            let timeout_secs = timeout_text
                .parse::<u64>()
                .map_err(|_| "超时必须是非负整数秒".to_owned())?;
            CustomToolTemplate::new(id, name, description, parameters, template_text)
                .and_then(|template| template.with_output_limit(output_limit))
                .and_then(|template| template.with_timeout_secs(timeout_secs))
                .and_then(|template| template.with_risk(risk))
                .and_then(|template| template.with_force_approval(force_approval))
                .map_err(|error| error.to_string())
        })();

        let template = match build {
            Ok(template) => template,
            Err(message) => {
                if let Some(form) = self.ai.custom_tools.form.as_mut() {
                    form.error = Some(message);
                }
                cx.notify();
                return;
            }
        };
        if let Err(error) = self.ai.custom_tools.registry.upsert(template) {
            if let Some(form) = self.ai.custom_tools.form.as_mut() {
                form.error = Some(error.to_string());
            }
            cx.notify();
            return;
        }
        self.ai.custom_tools.form = None;
        self.ai.custom_tools.error = None;
        self.ai.custom_tools.notice = Some(if editing_id.is_some() {
            "自定义工具模板已更新".to_owned()
        } else {
            "自定义工具模板已创建".to_owned()
        });
        self.persist_ai_custom_tools_now();
        cx.notify();
    }

    pub(super) fn delete_ai_custom_tool(&mut self, id: String, cx: &mut Context<Self>) {
        if self.ai.custom_tools.registry.remove(&id) {
            if self
                .ai
                .custom_tools
                .form
                .as_ref()
                .and_then(|form| form.editing_id.as_deref())
                == Some(id.as_str())
            {
                self.ai.custom_tools.form = None;
            }
            self.ai.custom_tools.error = None;
            self.ai.custom_tools.notice = Some("自定义工具模板已删除".to_owned());
            self.persist_ai_custom_tools_now();
        }
        cx.notify();
    }

    pub(super) fn import_ai_custom_tools_json(&mut self, cx: &mut Context<Self>) {
        let json = self
            .ai
            .custom_tools
            .json_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if json.is_empty() {
            self.ai.custom_tools.error = Some("请输入要导入的工具模板 JSON".to_owned());
            self.ai.custom_tools.notice = None;
            cx.notify();
            return;
        }
        match CustomToolRegistry::from_json(&json) {
            Ok(registry) => {
                let count = registry.len();
                self.ai.custom_tools.registry = registry;
                self.ai.custom_tools.error = None;
                self.ai.custom_tools.notice = Some(format!("已导入工具模板集合 · {count} 个工具"));
                self.persist_ai_custom_tools_now();
            }
            Err(registry_error) => match CustomToolTemplate::from_json(&json) {
                Ok(template) => {
                    let id = template.id.clone();
                    if let Err(error) = self.ai.custom_tools.registry.upsert(template) {
                        self.ai.custom_tools.error = Some(error.to_string());
                        self.ai.custom_tools.notice = None;
                    } else {
                        self.ai.custom_tools.error = None;
                        self.ai.custom_tools.notice = Some(format!("已导入单工具模板 · {id}"));
                        self.persist_ai_custom_tools_now();
                    }
                }
                Err(template_error) => {
                    self.ai.custom_tools.error = Some(format!(
                        "导入失败：{}；单模板解析也失败：{}",
                        registry_error, template_error
                    ));
                    self.ai.custom_tools.notice = None;
                }
            },
        }
        cx.notify();
    }

    pub(super) fn export_ai_custom_tools_json(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.ai.custom_tools.registry.to_json() {
            Ok(json) => {
                if let Some(input) = &self.ai.custom_tools.json_input {
                    input.update(cx, |state, cx| state.set_value(json.clone(), window, cx));
                }
                cx.write_to_clipboard(ClipboardItem::new_string(json));
                self.ai.custom_tools.error = None;
                self.ai.custom_tools.notice = Some("工具模板 JSON 已生成并复制到剪贴板".to_owned());
            }
            Err(error) => {
                self.ai.custom_tools.error = Some(format!("导出工具模板失败：{error}"));
                self.ai.custom_tools.notice = None;
            }
        }
        cx.notify();
    }

    fn persist_ai_custom_tools_now(&mut self) {
        if self.ai.preview {
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        if let Err(error) = runtime.save_ai_custom_tools_blocking(&self.ai.custom_tools.registry) {
            self.ai.custom_tools.error = Some(format!(
                "工具模板已保留在当前进程，但写入加密存储失败 ({}): {error}",
                error.code()
            ));
        }
    }

    pub(super) fn reset_ai_tool_audit_sync(&mut self) {
        self.ai.custom_tools.synced_tool_audit_count = 0;
    }

    pub(super) fn sync_ai_tool_audit(&mut self, cx: &mut Context<Self>) {
        let synced = self.ai.custom_tools.synced_tool_audit_count;
        let (events, total) = match self.ai.tool_loop.as_ref() {
            Some(tool_loop) if tool_loop.audit().len() > synced => (
                tool_loop.audit()[synced..].to_vec(),
                tool_loop.audit().len(),
            ),
            Some(tool_loop) => (Vec::new(), tool_loop.audit().len()),
            None => (Vec::new(), synced),
        };
        if events.is_empty() {
            return;
        }
        self.ai.custom_tools.synced_tool_audit_count = total;
        if let Err(error) = self.ai.custom_tools.audit.append_all(events) {
            self.ai.custom_tools.error = Some(format!("记录工具审计失败：{error}"));
        } else {
            self.persist_ai_tool_audit_now();
        }
        cx.notify();
    }

    pub(super) fn clear_ai_tool_audit(&mut self, cx: &mut Context<Self>) {
        if self.ai.streaming || self.ai.has_pending_tools() {
            return;
        }
        self.ai.custom_tools.audit.clear();
        self.ai.custom_tools.error = None;
        self.ai.custom_tools.notice = Some("工具审计记录已清空".to_owned());
        self.persist_ai_tool_audit_now();
        cx.notify();
    }

    pub(super) fn export_ai_tool_audit(
        &mut self,
        format: AiAuditExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let events = self.ai.custom_tools.audit.events();
        let result = match format {
            AiAuditExportFormat::Json => export_tool_audit_json(events),
            AiAuditExportFormat::Csv => export_tool_audit_csv(events),
            AiAuditExportFormat::Markdown => export_tool_audit_markdown(events),
        };
        match result {
            Ok(content) => {
                if let Some(input) = &self.ai.custom_tools.audit_output_input {
                    input.update(cx, |state, cx| state.set_value(content.clone(), window, cx));
                }
                cx.write_to_clipboard(ClipboardItem::new_string(content));
                self.ai.custom_tools.error = None;
                self.ai.custom_tools.notice =
                    Some("脱敏审计已导出到文本框并复制到剪贴板".to_owned());
            }
            Err(error) => {
                self.ai.custom_tools.error = Some(format!("导出审计失败：{error}"));
                self.ai.custom_tools.notice = None;
            }
        }
        cx.notify();
    }

    fn persist_ai_tool_audit_now(&mut self) {
        if self.ai.preview {
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        if let Err(error) = runtime.save_ai_tool_audit_blocking(&self.ai.custom_tools.audit) {
            self.ai.custom_tools.error = Some(format!(
                "审计已保留在当前进程，但写入加密存储失败 ({}): {error}",
                error.code()
            ));
        }
    }

    pub(super) fn ai_tab_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        let tab_button = |id: &'static str, label: String, tab: AiTab| {
            let button = Button::new(id)
                .h(px(28.))
                .px(px(10.))
                .rounded(px(7.))
                .on_click(cx.listener(move |this, _, _, cx| this.set_ai_tab(tab, cx)))
                .label(label);
            if self.ai.tab == tab {
                button.primary().into_any_element()
            } else {
                button.ghost().into_any_element()
            }
        };
        h_flex()
            .id("ai-tab-strip")
            .h(px(38.))
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .px(px(18.))
            .border_b_1()
            .border_color(theme::hairline_soft())
            .bg(theme::canvas())
            .child(tab_button("ai-tab-chat", "对话".to_owned(), AiTab::Chat))
            .child(tab_button(
                "ai-tab-knowledge",
                format!("知识库 · {}", self.ai.knowledge.base.documents().len()),
                AiTab::Knowledge,
            ))
            .child(tab_button(
                "ai-tab-tools",
                format!(
                    "工具与审计 · {} / {}",
                    self.ai.custom_tools.registry.len(),
                    self.ai.custom_tools.audit.len()
                ),
                AiTab::Tools,
            ))
            .child(div().flex_1())
            .when(self.ai.preview, |this| {
                this.child(
                    div()
                        .px(px(7.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .bg(theme::violet().opacity(0.12))
                        .text_size(px(9.5))
                        .text_color(theme::violet())
                        .child("预览 · 仅进程内"),
                )
            })
            .test_support()
            .into_any_element()
    }

    pub(super) fn ai_knowledge_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let knowledge = &self.ai.knowledge;
        let document_count = knowledge.base.documents().len();
        let chunk_count = knowledge.base.chunks().len();
        let byte_count = knowledge.base.total_content_bytes();
        let preview = self.ai.preview;

        let path_input = knowledge.import_path_input.as_ref().map(|input| {
            Input::new(input)
                .id("ai-kb-import-path-input")
                .w_full()
                .into_any_element()
        });
        let name_input = knowledge.import_name_input.as_ref().map(|input| {
            Input::new(input)
                .id("ai-kb-paste-name")
                .w_full()
                .into_any_element()
        });
        let paste_input = knowledge.paste_input.as_ref().map(|input| {
            Textarea::new(input)
                .accessibility_id("ai-kb-paste-text")
                .w_full()
                .max_h(px(130.))
                .into_any_element()
        });
        let search_input = knowledge.search_input.as_ref().map(|input| {
            Input::new(input)
                .id("ai-kb-search-input")
                .w_full()
                .into_any_element()
        });

        let mut documents = v_flex().w_full().gap(px(6.)).child(
            h_flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child(format!("文档 · {document_count}")),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme::text_faint())
                        .child(format!("{chunk_count} 个分块 · {byte_count} bytes")),
                ),
        );
        if knowledge.base.documents().is_empty() {
            documents = documents.child(
                div()
                    .id("ai-kb-empty")
                    .py(px(22.))
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child("知识库为空。可以粘贴文本，或在真实工作区导入安全的绝对路径文件（txt / md / html，单文档 ≤ 2 MiB）。")
                    .test_support(),
            );
        } else {
            for document in knowledge.base.documents() {
                let id = document.id.clone();
                let delete_id = id.clone();
                let path = document
                    .source_path
                    .as_deref()
                    .unwrap_or(document.source_name.as_str());
                let chunks = knowledge
                    .base
                    .chunks()
                    .iter()
                    .filter(|chunk| chunk.document_id == document.id)
                    .count();
                documents = documents.child(
                    h_flex()
                        .id(format!("ai-kb-doc-row-{id}"))
                        .w_full()
                        .items_center()
                        .gap(px(8.))
                        .p(px(9.))
                        .rounded(px(8.))
                        .bg(theme::surface_inset())
                        .border_1()
                        .border_color(theme::hairline_soft())
                        .child(theme::icon(IconName::FileText, 15., theme::violet()))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(2.))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .min_w(px(0.))
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(11.5))
                                                .font_semibold()
                                                .text_color(theme::text_strong())
                                                .child(document.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .px(px(5.))
                                                .py(px(2.))
                                                .rounded(px(4.))
                                                .bg(theme::violet().opacity(0.12))
                                                .text_size(px(9.))
                                                .text_color(theme::violet())
                                                .child(document.source_kind.label()),
                                        ),
                                )
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_faint())
                                        .child(format!(
                                            "{path} · {chunks} 块 · {} 字符 · #{}",
                                            document.content_chars,
                                            &document.content_hash[..12]
                                        )),
                                ),
                        )
                        .child(
                            Button::new(format!("ai-kb-delete-{id}"))
                                .ghost()
                                .h(px(28.))
                                .px(px(7.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_ai_knowledge_document(delete_id.clone(), cx)
                                }))
                                .child(theme::icon(IconName::Trash, 12., theme::text_muted())),
                        )
                        .test_support(),
                );
            }
        }

        let mut results = v_flex().w_full().gap(px(7.)).child(
            h_flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child("检索与引用预览"),
                )
                .when(!knowledge.search_query.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(format!("查询：{}", knowledge.search_query)),
                    )
                }),
        );
        if knowledge.results.is_empty() {
            results = results.child(
                div()
                    .id("ai-kb-no-results")
                    .py(px(12.))
                    .text_size(px(10.5))
                    .text_color(theme::text_faint())
                    .child(if knowledge.search_query.is_empty() {
                        "输入关键词后检索；命中片段会按最高分排序，并标注 [K1]、[K2] 供回答引用。"
                    } else {
                        "当前查询没有命中片段；回答不会附带知识库引用。"
                    })
                    .test_support(),
            );
        } else {
            for (index, hit) in knowledge.results.iter().enumerate() {
                let marker = format!("[K{}]", index + 1);
                let heading = hit
                    .heading
                    .as_deref()
                    .map(|heading| format!(" · {heading}"))
                    .unwrap_or_default();
                results = results.child(
                    v_flex()
                        .id(format!("ai-kb-result-{index}"))
                        .w_full()
                        .gap(px(4.))
                        .p(px(10.))
                        .rounded(px(9.))
                        .bg(theme::surface_inset())
                        .border_1()
                        .border_color(theme::violet().opacity(0.18))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .px(px(5.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .bg(theme::violet().opacity(0.16))
                                        .text_size(px(9.5))
                                        .font_semibold()
                                        .text_color(theme::violet())
                                        .child(marker),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_semibold()
                                        .text_color(theme::text_strong())
                                        .child(format!(
                                            "{} · {}{}",
                                            hit.document_title, hit.source_name, heading
                                        )),
                                )
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_faint())
                                        .child(format!("score {:.3}", hit.score)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme::text_muted())
                                .child(hit.snippet.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(9.))
                                .text_color(theme::text_faint())
                                .child(format!(
                                    "chars {}–{} · 来源 {}",
                                    hit.char_start,
                                    hit.char_end,
                                    hit.source_path
                                        .as_deref()
                                        .unwrap_or(hit.source_name.as_str())
                                )),
                        )
                        .test_support(),
                );
            }
        }

        v_flex()
            .id("ai-kb-view")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(12.))
            .p(px(18.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon_tile(IconName::Database, theme::violet(), 34.))
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child("本地知识库"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child("文档按标题与段落切块，使用关键词 BM25、短语与标题加权检索；回答只携带预算内的引用片段。"),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("ai-kb-use-toggle")
                            .secondary()
                            .h(px(30.))
                            .px(px(10.))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_ai_knowledge_context(cx)),
                            )
                            .label(if self.ai.knowledge_enabled {
                                "对话附带 · 开"
                            } else {
                                "对话附带 · 关"
                            }),
                    )
                    .child(
                        Button::new("ai-kb-rebuild")
                            .secondary()
                            .h(px(30.))
                            .px(px(10.))
                            .disabled(document_count == 0)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.rebuild_ai_knowledge_index(cx)),
                            )
                            .label("重建索引"),
                    )
                    .child(
                        Button::new("ai-kb-clear")
                            .secondary()
                            .h(px(30.))
                            .px(px(10.))
                            .disabled(document_count == 0)
                            .on_click(cx.listener(|this, _, _, cx| this.clear_ai_knowledge(cx)))
                            .label("清空"),
                    ),
            )
            .when(preview, |this| {
                this.child(notice_banner(
                    theme::violet(),
                    IconName::Info,
                    "预览模式：使用进程内演示文档，不读取磁盘或网络；真实工作区会将知识库内容加密保存。",
                ))
            })
            .when_some(knowledge.error.clone(), |this, error| {
                this.child(
                    div()
                        .id("ai-kb-error")
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .bg(theme::danger().opacity(0.09))
                        .border_1()
                        .border_color(theme::danger().opacity(0.24))
                        .text_size(px(10.5))
                        .text_color(theme::danger())
                        .child(error)
                        .test_support(),
                )
            })
            .when_some(knowledge.notice.clone(), |this, notice| {
                this.child(
                    div()
                        .id("ai-kb-notice")
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .bg(theme::surface_inset())
                        .text_size(px(10.5))
                        .text_color(theme::text_muted())
                        .child(notice)
                        .test_support(),
                )
            })
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("从安全绝对路径导入"),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex_1().min_w(px(0.)).when_some(path_input, |this, input| this.child(input)))
                            .child(
                                Button::new("ai-kb-import-path")
                                    .primary()
                                    .h(px(30.))
                                    .px(px(11.))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.import_ai_knowledge_from_path(cx)
                                        }),
                                    )
                                    .label("导入路径"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child("仅读取普通文件；拒绝相对路径、目录越界与符号链接。支持 .txt / .md / .html，单文档上限 2 MiB。"),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("粘贴文本导入"),
                    )
                    .child(
                        div()
                            .w_full()
                            .when_some(name_input, |this, input| this.child(input)),
                    )
                    .child(
                        div()
                            .id("ai-kb-paste-text")
                            .w_full()
                            .rounded(px(8.))
                            .bg(theme::input_bg())
                            .border_1()
                            .border_color(theme::hairline())
                            .when_some(paste_input, |this, input| this.child(input))
                            .test_support(),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("ai-kb-import-paste")
                                    .primary()
                                    .h(px(30.))
                                    .px(px(11.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.import_ai_knowledge_from_paste(window, cx)
                                    }))
                                    .label("导入粘贴文本"),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("HTML 会在导入时移除 script、style、iframe 等危险标签并解码实体。"),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex_1().min_w(px(0.)).when_some(search_input, |this, input| this.child(input)))
                            .child(
                                Button::new("ai-kb-search")
                                    .secondary()
                                    .h(px(30.))
                                    .px(px(11.))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.search_ai_knowledge(cx)),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(theme::icon(
                                                IconName::Search,
                                                12.,
                                                theme::text_body(),
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .text_color(theme::text_body())
                                                    .child("检索"),
                                            ),
                                    ),
                            ),
                    )
                    .child(results),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .child(documents),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn ai_custom_tools_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let tools = &self.ai.custom_tools;
        let preview = self.ai.preview;
        let form = tools
            .form
            .as_ref()
            .map(|form| self.ai_custom_tool_form_view(form, cx));

        let mut tool_list = v_flex().w_full().gap(px(7.)).child(
            h_flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child(format!("工具模板 · {}", tools.registry.len())),
                )
                .child(div().flex_1())
                .child(
                    Button::new("ai-custom-tool-new")
                        .primary()
                        .h(px(29.))
                        .px(px(10.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_ai_custom_tool_form(None, window, cx)
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(5.))
                                .child(theme::icon(IconName::Plus, 12., theme::primary_ink()))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme::primary_ink())
                                        .child("新增工具"),
                                ),
                        ),
                ),
        );
        if tools.registry.is_empty() {
            tool_list = tool_list.child(
                div()
                    .id("ai-custom-tool-empty")
                    .py(px(18.))
                    .text_size(px(10.5))
                    .text_color(theme::text_faint())
                    .child("还没有自定义工具模板。新增模板或导入 JSON 后，可在列表中查看风险、审批策略与命令模板。")
                    .test_support(),
            );
        } else {
            for tool in tools.registry.tools() {
                let id = tool.id.clone();
                let edit_id = id.clone();
                let delete_id = id.clone();
                tool_list = tool_list.child(
                    v_flex()
                        .id(format!("ai-custom-tool-row-{id}"))
                        .w_full()
                        .gap(px(5.))
                        .p(px(10.))
                        .rounded(px(9.))
                        .bg(theme::surface_inset())
                        .border_1()
                        .border_color(if tool.risk == ToolRisk::High {
                            theme::danger().opacity(0.25)
                        } else {
                            theme::hairline_soft()
                        })
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_semibold()
                                        .text_color(theme::text_strong())
                                        .child(tool.name.clone()),
                                )
                                .child(
                                    div()
                                        .px(px(5.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .bg(theme::surface())
                                        .text_size(px(9.))
                                        .text_color(theme::text_muted())
                                        .child(tool.id.clone()),
                                )
                                .child(
                                    div()
                                        .px(px(5.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .bg(match tool.risk {
                                            ToolRisk::High => theme::danger().opacity(0.12),
                                            _ => theme::warning().opacity(0.12),
                                        })
                                        .text_size(px(9.))
                                        .text_color(match tool.risk {
                                            ToolRisk::High => theme::danger(),
                                            _ => theme::warning(),
                                        })
                                        .child(tool.risk.label()),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(if tool.requires_approval() {
                                            theme::success()
                                        } else {
                                            theme::danger()
                                        })
                                        .child("强制审批"),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new(format!("ai-custom-tool-edit-{id}"))
                                        .ghost()
                                        .h(px(27.))
                                        .px(px(7.))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_ai_custom_tool_form(
                                                Some(edit_id.clone()),
                                                window,
                                                cx,
                                            )
                                        }))
                                        .child(theme::icon(
                                            IconName::Pencil,
                                            12.,
                                            theme::text_muted(),
                                        )),
                                )
                                .child(
                                    Button::new(format!("ai-custom-tool-delete-{id}"))
                                        .ghost()
                                        .h(px(27.))
                                        .px(px(7.))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.delete_ai_custom_tool(delete_id.clone(), cx)
                                        }))
                                        .child(theme::icon(
                                            IconName::Trash,
                                            12.,
                                            theme::text_muted(),
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme::text_muted())
                                .child(tool.description.clone()),
                        )
                        .child(
                            div()
                                .p(px(7.))
                                .rounded(px(6.))
                                .bg(theme::surface())
                                .font_family("monospace")
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(tool.command_template.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(9.))
                                .text_color(theme::text_faint())
                                .child(format!(
                                    "超时 {}s · 输出上限 {} 字符 · POSIX 单引号转义 · 高风险或模板命令均须审批",
                                    tool.timeout_secs, tool.output_limit_chars
                                )),
                        )
                        .test_support(),
                );
            }
        }

        let json_input = tools.json_input.as_ref().map(|input| {
            Textarea::new(input)
                .accessibility_id("ai-custom-tool-json")
                .w_full()
                .max_h(px(170.))
                .into_any_element()
        });
        let audit_output_input = tools.audit_output_input.as_ref().map(|input| {
            Textarea::new(input)
                .accessibility_id("ai-audit-export-output")
                .w_full()
                .max_h(px(150.))
                .into_any_element()
        });

        let mut audit_rows = v_flex().id("ai-audit-list").w_full().gap(px(5.)).child(
            h_flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child(format!("审计事件 · {}", tools.audit.len())),
                )
                .child(div().flex_1())
                .child(
                    Button::new("ai-audit-export-json")
                        .secondary()
                        .h(px(28.))
                        .px(px(8.))
                        .disabled(tools.audit.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.export_ai_tool_audit(AiAuditExportFormat::Json, window, cx)
                        }))
                        .label("导出 JSON"),
                )
                .child(
                    Button::new("ai-audit-export-csv")
                        .secondary()
                        .h(px(28.))
                        .px(px(8.))
                        .disabled(tools.audit.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.export_ai_tool_audit(AiAuditExportFormat::Csv, window, cx)
                        }))
                        .label("导出 CSV"),
                )
                .child(
                    Button::new("ai-audit-export-markdown")
                        .secondary()
                        .h(px(28.))
                        .px(px(8.))
                        .disabled(tools.audit.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.export_ai_tool_audit(AiAuditExportFormat::Markdown, window, cx)
                        }))
                        .label("导出 Markdown"),
                )
                .child(
                    Button::new("ai-audit-clear")
                        .ghost()
                        .h(px(28.))
                        .px(px(7.))
                        .disabled(
                            tools.audit.is_empty()
                                || self.ai.streaming
                                || self.ai.has_pending_tools(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.clear_ai_tool_audit(cx)))
                        .child(theme::icon(IconName::Trash, 12., theme::text_muted())),
                ),
        );
        if tools.audit.is_empty() {
            audit_rows = audit_rows.child(
                div()
                    .id("ai-audit-empty")
                    .py(px(12.))
                    .text_size(px(10.5))
                    .text_color(theme::text_faint())
                    .child("暂无审计事件。Agent 工具批准、拒绝与反馈回合会记录元数据；不保存参数值或输出全文。")
                    .test_support(),
            );
        } else {
            for (index, event) in tools.audit.events().iter().enumerate() {
                audit_rows = audit_rows.child(
                    h_flex()
                        .id(format!("ai-audit-row-{index}"))
                        .w_full()
                        .items_center()
                        .gap(px(7.))
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(7.))
                        .bg(theme::surface_inset())
                        .child(
                            div()
                                .text_size(px(9.))
                                .text_color(theme::text_faint())
                                .child(format!("#{}", event.sequence)),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_semibold()
                                .text_color(theme::text_strong())
                                .child(
                                    event
                                        .tool_name
                                        .clone()
                                        .unwrap_or_else(|| "系统回合".to_owned()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(theme::text_muted())
                                .child(audit_action_label(event.action)),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(event.risk.map(|risk| risk.label()).unwrap_or("—")),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(audit_scope_label(event.scope)),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_size(px(9.))
                                .text_color(theme::text_faint())
                                .child(format!("{} ms", event.timestamp_ms)),
                        )
                        .test_support(),
                );
            }
        }

        v_flex()
            .id("ai-custom-tools-view")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(12.))
            .p(px(18.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon_tile(IconName::ShieldCheck, theme::violet(), 34.))
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child("自定义工具与审计"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child("模板只支持 JSON Schema 基础类型子集与 POSIX 命令；所有自定义工具至少 Medium 风险并要求审批，渲染参数时始终使用单引号转义。"),
                            ),
                    ),
            )
            .when(preview, |this| {
                this.child(notice_banner(
                    theme::violet(),
                    IconName::Info,
                    "预览模式：使用进程内演示工具与审计，不读写磁盘或网络；真实工作区会加密保存。",
                ))
            })
            .when_some(tools.error.clone(), |this, error| {
                this.child(
                    div()
                        .id("ai-custom-tool-error")
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .bg(theme::danger().opacity(0.09))
                        .border_1()
                        .border_color(theme::danger().opacity(0.24))
                        .text_size(px(10.5))
                        .text_color(theme::danger())
                        .child(error)
                        .test_support(),
                )
            })
            .when_some(tools.notice.clone(), |this, notice| {
                this.child(
                    div()
                        .id("ai-custom-tool-notice")
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .bg(theme::surface_inset())
                        .text_size(px(10.5))
                        .text_color(theme::text_muted())
                        .child(notice)
                        .test_support(),
                )
            })
            .when_some(form, |this, form| {
                this.child(
                    v_flex()
                        .w_full()
                        .p(px(12.))
                        .rounded(px(10.))
                        .bg(theme::surface())
                        .border_1()
                        .border_color(theme::violet().opacity(0.30))
                        .child(form),
                )
            })
            .child(
                v_flex()
                    .w_full()
                    .gap(px(9.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .child(tool_list),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("导入 / 导出模板 JSON"),
                    )
                    .child(
                        div()
                            .id("ai-custom-tool-json")
                            .w_full()
                            .rounded(px(8.))
                            .bg(theme::input_bg())
                            .border_1()
                            .border_color(theme::hairline())
                            .when_some(json_input, |this, input| this.child(input))
                            .test_support(),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("ai-custom-tool-import")
                                    .primary()
                                    .h(px(29.))
                                    .px(px(10.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.import_ai_custom_tools_json(cx)
                                    }))
                                    .label("导入 JSON"),
                            )
                            .child(
                                Button::new("ai-custom-tool-export")
                                    .secondary()
                                    .h(px(29.))
                                    .px(px(10.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export_ai_custom_tools_json(window, cx)
                                    }))
                                    .label("导出 JSON"),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("支持工具集合或单模板；版本必须为 1，重复 ID、非法 schema、缺字段和超限都会拒绝。导出结果同时复制到剪贴板。"),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .child(audit_rows)
                    .child(
                        div()
                            .id("ai-audit-export-output")
                            .w_full()
                            .rounded(px(8.))
                            .bg(theme::input_bg())
                            .border_1()
                            .border_color(theme::hairline())
                            .when_some(audit_output_input, |this, input| this.child(input))
                            .test_support(),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    fn ai_custom_tool_form_view(
        &self,
        form: &AiCustomToolForm,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editing = form.editing_id.is_some();
        let field = |label: &'static str, input: AnyElement| {
            v_flex()
                .flex_1()
                .min_w(px(0.))
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(9.5))
                        .text_color(theme::text_faint())
                        .child(label),
                )
                .child(input)
                .into_any_element()
        };
        let risk_button = |risk: ToolRisk, id: &'static str| {
            let active = form.risk == risk;
            let button = Button::new(id)
                .h(px(28.))
                .px(px(9.))
                .on_click(cx.listener(move |this, _, _, cx| this.set_ai_custom_tool_risk(risk, cx)))
                .label(risk.label());
            if active {
                button.primary().into_any_element()
            } else {
                button.secondary().into_any_element()
            }
        };
        let effective_force = form.force_approval || form.risk == ToolRisk::High;
        v_flex()
            .w_full()
            .gap(px(9.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child(if editing {
                                "编辑自定义工具"
                            } else {
                                "新增自定义工具"
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child("仅允许基础参数与固定可执行命令；占位符不得出现在引号内"),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(field(
                        if editing { "工具 ID（编辑时保持不变）" } else { "工具 ID" },
                        Input::new(&form.id_input)
                            .id("ai-custom-tool-id")
                            .w_full()
                            .into_any_element(),
                    ))
                    .child(field(
                        "名称",
                        Input::new(&form.name_input)
                            .id("ai-custom-tool-name")
                            .w_full()
                            .into_any_element(),
                    )),
            )
            .child(field(
                "说明（模型可见）",
                Input::new(&form.description_input)
                    .id("ai-custom-tool-description")
                    .w_full()
                    .into_any_element(),
            ))
            .child(field(
                "参数 JSON Schema（type: string / number / integer / boolean；required、enum、minimum、maximum、maxLength）",
                div()
                    .id("ai-custom-tool-schema")
                    .w_full()
                    .rounded(px(8.))
                    .bg(theme::input_bg())
                    .border_1()
                    .border_color(theme::hairline())
                    .child(
                        Textarea::new(&form.schema_input)
                            .accessibility_id("ai-custom-tool-schema")
                            .w_full()
                            .max_h(px(180.)),
                    )
                    .test_support()
                    .into_any_element(),
            ))
            .child(field(
                "POSIX 命令模板（占位符格式 {{name}}，禁止管道、重定向、命令替换与换行）",
                Input::new(&form.template_input)
                    .id("ai-custom-tool-template")
                    .w_full()
                    .into_any_element(),
            ))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(field(
                        "超时（秒，1–300）",
                        Input::new(&form.timeout_input)
                            .id("ai-custom-tool-timeout")
                            .w_full()
                            .into_any_element(),
                    ))
                    .child(field(
                        "输出上限（字符，256–1000000）",
                        Input::new(&form.output_limit_input)
                            .id("ai-custom-tool-output-limit")
                            .w_full()
                            .into_any_element(),
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child("风险等级"),
                    )
                    .child(risk_button(ToolRisk::Medium, "ai-custom-tool-risk-medium"))
                    .child(risk_button(ToolRisk::High, "ai-custom-tool-risk-high"))
                    .child(
                        Button::new("ai-custom-tool-force-approval")
                            .secondary()
                            .h(px(28.))
                            .px(px(9.))
                            .disabled(form.risk == ToolRisk::High)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_ai_custom_tool_force_approval(cx)
                            }))
                            .label(if effective_force {
                                "强制审批 · 开"
                            } else {
                                "强制审批 · 关"
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(if form.risk == ToolRisk::High {
                                theme::danger()
                            } else {
                                theme::warning()
                            })
                            .child(if form.risk == ToolRisk::High {
                                "高风险命令强制审批"
                            } else {
                                "所有自定义工具执行前均需审批"
                            }),
                    ),
            )
            .when_some(form.error.clone(), |this, error| {
                this.child(
                    div()
                        .id("ai-custom-tool-form-error")
                        .text_size(px(10.5))
                        .text_color(theme::danger())
                        .child(error)
                        .test_support(),
                )
            })
            .child(
                h_flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        Button::new("ai-custom-tool-save")
                            .primary()
                            .h(px(30.))
                            .px(px(11.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_ai_custom_tool_form(cx)
                            }))
                            .label(if editing { "保存修改" } else { "创建工具" }),
                    )
                    .child(
                        Button::new("ai-custom-tool-cancel")
                            .secondary()
                            .h(px(30.))
                            .px(px(10.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_ai_custom_tool_form(cx)
                            }))
                            .label("取消"),
                    ),
            )
            .into_any_element()
    }
}

fn audit_action_label(action: ToolAuditAction) -> &'static str {
    match action {
        ToolAuditAction::AutoApproved => "自动批准",
        ToolAuditAction::Approved => "已批准",
        ToolAuditAction::Denied => "已拒绝",
        ToolAuditAction::Executed => "已执行",
        ToolAuditAction::ExecutionFailed => "执行失败",
        ToolAuditAction::FeedbackRound => "结果回传",
    }
}

fn audit_scope_label(scope: Option<ToolApprovalScope>) -> &'static str {
    match scope {
        Some(ToolApprovalScope::Once) => "仅一次",
        Some(ToolApprovalScope::Session) => "本会话",
        None => "—",
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use orbit_ai::{
        ChatRole, ToolApprovalScope as AuditApprovalScope, ToolAuditAction, ToolAuditEvent,
        ToolRisk,
    };

    use crate::app::OrbitShell;
    use crate::model::AppSection;

    fn close_ai_composer_question() -> &'static str {
        "如何排查 nonce 校验失败？"
    }

    #[gpui_kit::test]
    fn ai_knowledge_preview_imports_searches_and_attaches_citations(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-ai", app);
            window.render_frame(app);
            assert_eq!(view.read(app).model.active_section, AppSection::Ai);
            window.click("ai-tab-knowledge", app);
            window.render_frame(app);
            assert!(window.try_find("ai-kb-view").is_some());
            assert!(window.try_find("ai-kb-import-path-input").is_some());
            assert!(window.try_find("ai-kb-paste-text").is_some());
            assert!(window.try_find("ai-kb-search-input").is_some());
            assert_eq!(view.read(app).ai.knowledge.base.documents().len(), 2);

            let name = view
                .read(app)
                .ai
                .knowledge
                .import_name_input
                .clone()
                .expect("paste name input");
            let body = view
                .read(app)
                .ai
                .knowledge
                .paste_input
                .clone()
                .expect("paste text input");
            let search = view
                .read(app)
                .ai
                .knowledge
                .search_input
                .clone()
                .expect("search input");
            name.update(app, |state, cx| state.set_value("payment.md", window, cx));
            body.update(app, |state, cx| {
                state.set_value(
                    "# 支付排障\n\n支付宝回调 nonce 校验失败时，检查证书轮换与服务器时间。",
                    window,
                    cx,
                )
            });
            search.update(app, |state, cx| state.set_value("nonce 证书", window, cx));
            window.render_frame(app);
            window.click("ai-kb-import-paste", app);
            window.render_frame(app);
            assert_eq!(view.read(app).ai.knowledge.base.documents().len(), 3);
            assert!(
                view.read(app)
                    .ai
                    .knowledge
                    .notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("文档已导入"))
            );
            window.click("ai-kb-search", app);
            window.render_frame(app);
            assert!(!view.read(app).ai.knowledge.results.is_empty());
            assert_eq!(
                view.read(app).ai.knowledge.results[0].source_name,
                "payment.md"
            );
            assert!(window.try_find("ai-kb-result-0").is_some());

            window.click("ai-tab-chat", app);
            window.render_frame(app);
            let prompt = view
                .read(app)
                .ai
                .prompt_input
                .clone()
                .expect("prompt input");
            prompt.update(app, |state, cx| {
                state.set_value(close_ai_composer_question(), window, cx)
            });
            window.render_frame(app);
            assert!(window.try_find("ai-kb-use-toggle").is_some());
            window.click("ai-send-message", app);
            window.render_frame(app);
            assert!(view.read(app).ai.streaming);
        });

        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            cx.executor().advance_clock(Duration::from_millis(200));
            cx.run_until_parked();
            let finished = cx.update(|_, app| {
                let shell = view.read(app);
                !shell.ai.streaming
                    && shell
                        .ai
                        .selected_session()
                        .and_then(|session| {
                            session
                                .messages
                                .iter()
                                .rev()
                                .find(|message| message.role == ChatRole::Assistant)
                        })
                        .is_some_and(|message| {
                            message.content.contains("知识库引用") && !message.sources.is_empty()
                        })
            });
            if finished {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "preview knowledge stream timed out"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        cx.update(|window, app| {
            window.render_frame(app);
            let shell = view.read(app);
            let assistant = shell
                .ai
                .selected_session()
                .expect("session")
                .messages
                .iter()
                .rev()
                .find(|message| message.role == ChatRole::Assistant)
                .expect("assistant response");
            assert_eq!(assistant.sources[0].marker, "[K1]");
            assert_eq!(assistant.sources[0].source_name, "payment.md");
            assert!(assistant.content.contains("[K1]"));
            assert!(window.try_find("ai-source-K1").is_some());
        });
    }

    #[gpui_kit::test]
    fn ai_knowledge_preview_reports_errors_and_supports_delete_rebuild_clear(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-ai", app);
            window.render_frame(app);
            window.click("ai-tab-knowledge", app);
            window.render_frame(app);
            let path = view
                .read(app)
                .ai
                .knowledge
                .import_path_input
                .clone()
                .expect("path input");
            path.update(app, |state, cx| {
                state.set_value("/tmp/should-not-read.md", window, cx)
            });
            let name = view
                .read(app)
                .ai
                .knowledge
                .import_name_input
                .clone()
                .expect("name input");
            let body = view
                .read(app)
                .ai
                .knowledge
                .paste_input
                .clone()
                .expect("paste input");
            name.update(app, |state, cx| state.set_value("bad.exe", window, cx));
            body.update(app, |state, cx| state.set_value("ignored", window, cx));
            window.render_frame(app);

            window.click("ai-kb-import-path", app);
            window.render_frame(app);
            assert!(window.try_find("ai-kb-error").is_some());
            assert!(
                view.read(app)
                    .ai
                    .knowledge
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("预览模式不读取本地文件"))
            );
            assert_eq!(view.read(app).ai.knowledge.base.documents().len(), 2);

            window.click("ai-kb-import-paste", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .ai
                    .knowledge
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("unsupported"))
            );

            let first_id = view.read(app).ai.knowledge.base.documents()[0].id.clone();
            window.click(format!("ai-kb-delete-{first_id}"), app);
            window.render_frame(app);
            assert_eq!(view.read(app).ai.knowledge.base.documents().len(), 1);
            window.click("ai-kb-rebuild", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .ai
                    .knowledge
                    .notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("索引已重建"))
            );
            window.click("ai-kb-clear", app);
            window.render_frame(app);
            assert!(view.read(app).ai.knowledge.base.is_empty());
            assert!(window.try_find("ai-kb-empty").is_some());
        });
    }

    #[gpui_kit::test]
    fn ai_custom_tools_preview_validates_crud_and_json_roundtrip(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-ai", app);
            window.render_frame(app);
            window.click("ai-tab-tools", app);
            window.render_frame(app);
            assert!(window.try_find("ai-custom-tools-view").is_some());
            assert_eq!(view.read(app).ai.custom_tools.registry.len(), 1);
            assert!(window.try_find("ai-custom-tool-row-grep_logs").is_some());
            assert!(window.try_find("ai-audit-row-0").is_some());

            window.click("ai-custom-tool-new", app);
            window.render_frame(app);
            assert!(window.try_find("ai-custom-tool-id").is_some());
            assert!(window.try_find("ai-custom-tool-schema").is_some());
            window.click("ai-custom-tool-save", app);
            window.render_frame(app);
            assert!(window.try_find("ai-custom-tool-form-error").is_some());

            let form = view
                .read(app)
                .ai
                .custom_tools
                .form
                .as_ref()
                .expect("custom tool form");
            let id = form.id_input.clone();
            let name = form.name_input.clone();
            let description = form.description_input.clone();
            let schema = form.schema_input.clone();
            let template = form.template_input.clone();
            let timeout = form.timeout_input.clone();
            let output = form.output_limit_input.clone();
            id.update(app, |state, cx| {
                state.set_value("cleanup_cache", window, cx)
            });
            name.update(app, |state, cx| {
                state.set_value("清理缓存", window, cx)
            });
            description.update(app, |state, cx| {
                state.set_value("删除指定缓存文件前等待批准", window, cx)
            });
            schema.update(app, |state, cx| {
                state.set_value(
                    r#"{"type":"object","properties":{"path":{"type":"string","maxLength":256}},"required":["path"],"additionalProperties":false}"#,
                    window,
                    cx,
                )
            });
            template.update(app, |state, cx| {
                state.set_value("rm -f {{path}}", window, cx)
            });
            timeout.update(app, |state, cx| state.set_value("20", window, cx));
            output.update(app, |state, cx| {
                state.set_value("4096", window, cx)
            });
            window.render_frame(app);
            window.click("ai-custom-tool-save", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .ai
                    .custom_tools
                    .form
                    .as_ref()
                    .and_then(|form| form.error.as_deref())
                    .is_some_and(|error| error.contains("高风险"))
            );

            window.click("ai-custom-tool-risk-high", app);
            window.render_frame(app);
            window.click("ai-custom-tool-save", app);
            window.render_frame(app);
            assert!(view.read(app).ai.custom_tools.form.is_none());
            assert_eq!(view.read(app).ai.custom_tools.registry.len(), 2);
            assert!(
                view.read(app)
                    .ai
                    .custom_tools
                    .registry
                    .get("cleanup_cache")
                    .is_some_and(|tool| tool.risk == ToolRisk::High && tool.requires_approval())
            );
            assert!(window.try_find("ai-custom-tool-row-cleanup_cache").is_some());

            window.click("ai-custom-tool-edit-cleanup_cache", app);
            window.render_frame(app);
            let description = view
                .read(app)
                .ai
                .custom_tools
                .form
                .as_ref()
                .expect("edit form")
                .description_input
                .clone();
            description.update(app, |state, cx| {
                state.set_value("更新后的清理说明", window, cx)
            });
            window.render_frame(app);
            window.click("ai-custom-tool-save", app);
            window.render_frame(app);
            assert_eq!(view.read(app).ai.custom_tools.registry.len(), 2);
            assert_eq!(
                view.read(app)
                    .ai
                    .custom_tools
                    .registry
                    .get("cleanup_cache")
                    .expect("edited tool")
                    .description,
                "更新后的清理说明"
            );

            window.click("ai-custom-tool-export", app);
            window.render_frame(app);
            let exported = app
                .read_from_clipboard()
                .and_then(|item| item.text())
                .expect("exported JSON clipboard");
            let document: serde_json::Value =
                serde_json::from_str(&exported).expect("tool export JSON");
            assert_eq!(document["version"], 1);
            assert_eq!(document["tools"].as_array().expect("tools").len(), 2);
            assert!(exported.contains("cleanup_cache"));
            assert!(
                view.read(app)
                    .ai
                    .custom_tools
                    .json_input
                    .as_ref()
                    .is_some_and(|input| input.read(app).value().contains("cleanup_cache"))
            );

            window.click("ai-custom-tool-delete-cleanup_cache", app);
            window.render_frame(app);
            assert_eq!(view.read(app).ai.custom_tools.registry.len(), 1);

            let json_input = view
                .read(app)
                .ai
                .custom_tools
                .json_input
                .clone()
                .expect("tool json input");
            json_input.update(app, |state, cx| {
                state.set_value("{", window, cx)
            });
            window.render_frame(app);
            window.click("ai-custom-tool-import", app);
            window.render_frame(app);
            assert!(window.try_find("ai-custom-tool-error").is_some());

            json_input.update(app, |state, cx| {
                state.set_value(exported.clone(), window, cx)
            });
            window.render_frame(app);
            window.click("ai-custom-tool-import", app);
            window.render_frame(app);
            assert_eq!(view.read(app).ai.custom_tools.registry.len(), 2);
            assert!(view.read(app).ai.custom_tools.error.is_none());
        });
    }

    #[gpui_kit::test]
    fn ai_audit_preview_exports_redacted_json_csv_and_markdown(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());

        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-ai", app);
            window.render_frame(app);
            window.click("ai-tab-tools", app);
            window.render_frame(app);

            view.update(app, |shell, cx| {
                shell
                    .ai
                    .custom_tools
                    .audit
                    .append(ToolAuditEvent {
                        sequence: 99,
                        timestamp_ms: 1_700_000_001_000,
                        call_id: Some("api_key=sk-ui-audit-secret".to_owned()),
                        tool_name: Some("password=hunter2".to_owned()),
                        risk: Some(ToolRisk::High),
                        action: ToolAuditAction::Denied,
                        scope: Some(AuditApprovalScope::Once),
                    })
                    .expect("append sensitive audit fixture");
                cx.notify();
            });
            window.render_frame(app);
            assert!(window.try_find("ai-audit-row-1").is_some());

            window.click("ai-audit-export-json", app);
            window.render_frame(app);
            let json = app
                .read_from_clipboard()
                .and_then(|item| item.text())
                .expect("audit JSON");
            assert!(json.contains("\"version\": 1"));
            assert!(json.contains("call-"));
            assert!(!json.contains("sk-ui-audit-secret"));
            assert!(!json.contains("hunter2"));
            assert!(
                view.read(app)
                    .ai
                    .custom_tools
                    .audit_output_input
                    .as_ref()
                    .is_some_and(|input| input.read(app).value().contains("call-"))
            );

            window.click("ai-audit-export-csv", app);
            window.render_frame(app);
            let csv = app
                .read_from_clipboard()
                .and_then(|item| item.text())
                .expect("audit CSV");
            assert!(
                csv.starts_with("sequence,timestamp_ms,tool_name,risk,action,scope,call_ref\n")
            );
            assert!(csv.contains("denied"));
            assert!(!csv.contains("sk-ui-audit-secret"));
            assert!(!csv.contains("hunter2"));

            window.click("ai-audit-export-markdown", app);
            window.render_frame(app);
            let markdown = app
                .read_from_clipboard()
                .and_then(|item| item.text())
                .expect("audit Markdown");
            assert!(markdown.starts_with("# AI 工具审计"));
            assert!(!markdown.contains("sk-ui-audit-secret"));
            assert!(!markdown.contains("hunter2"));
            assert!(
                view.read(app)
                    .ai
                    .custom_tools
                    .notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("脱敏审计"))
            );

            window.click("ai-audit-clear", app);
            window.render_frame(app);
            assert!(view.read(app).ai.custom_tools.audit.is_empty());
            assert!(window.try_find("ai-audit-empty").is_some());
        });
    }
}
