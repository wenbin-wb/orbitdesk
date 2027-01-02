//! 文件工作台工具弹层：递归搜索、批量重命名、远程下载与安全归档。

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileToolsTab {
    Search,
    Rename,
    Download,
    Archive,
}

impl FileToolsTab {
    const ALL: [Self; 4] = [Self::Search, Self::Rename, Self::Download, Self::Archive];

    const fn id(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Rename => "rename",
            Self::Download => "download",
            Self::Archive => "archive",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Search => "搜索",
            Self::Rename => "批量重命名",
            Self::Download => "URL 下载",
            Self::Archive => "归档",
        }
    }
}

pub(super) struct FileToolsDialog {
    pub(super) node_id: String,
    pub(super) node_name: String,
    pub(super) directory: String,
    pub(super) preview: bool,
    pub(super) tab: FileToolsTab,
    pub(super) busy: bool,
    pub(super) error: Option<String>,
    pub(super) status: Option<String>,
    pub(super) search_keyword: Entity<InputState>,
    pub(super) search_min_size: Entity<InputState>,
    pub(super) search_max_size: Entity<InputState>,
    pub(super) search_depth: Entity<InputState>,
    pub(super) search_kind: Option<RemoteSearchEntryKind>,
    pub(super) search_results: Vec<RemoteSearchEntry>,
    pub(super) last_search_query: Option<RemoteSearchQuery>,
    pub(super) rename_find: Entity<InputState>,
    pub(super) rename_replace: Entity<InputState>,
    pub(super) rename_prefix: Entity<InputState>,
    pub(super) rename_suffix: Entity<InputState>,
    pub(super) rename_regex: bool,
    pub(super) rename_replace_all: bool,
    pub(super) rename_entries: Vec<String>,
    pub(super) rename_selected: Vec<String>,
    pub(super) rename_plan: Option<BatchRenamePlan>,
    pub(super) rename_preview_rule: Option<(Vec<String>, BatchRenameRule)>,
    pub(super) rename_confirming: bool,
    pub(super) download_url: Entity<InputState>,
    pub(super) download_filename: Entity<InputState>,
    pub(super) archive_format: ArchiveFormat,
    pub(super) archive_entries: Vec<String>,
    pub(super) archive_selected: Vec<String>,
    pub(super) archive_path: Entity<InputState>,
    pub(super) extract_destination: Entity<InputState>,
    pub(super) archive_members: Vec<String>,
}

impl OrbitShell {
    pub(super) fn open_file_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.protocol != MachineProtocol::Ssh {
            self.model.activity = "搜索、批量重命名、URL 下载与归档仅支持 SSH/SFTP 节点".to_owned();
            cx.notify();
            return;
        }
        if browser.loading {
            return;
        }
        let entries = browser
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect::<Vec<_>>();
        let dialog = FileToolsDialog::new(
            browser.node_id.clone(),
            browser.node_name.clone(),
            browser.path.clone(),
            entries,
            false,
            window,
            cx,
        );
        self.file_tools_dialog = Some(dialog);
        self.model.activity = "已打开文件工具".to_owned();
        cx.notify();
    }

    pub(super) fn open_file_tools_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let node = self.model.selected().cloned();
        let dialog = FileToolsDialog::new(
            node.as_ref()
                .map(|node| node.id.clone())
                .unwrap_or_default(),
            node.as_ref()
                .map(|node| node.name.clone())
                .unwrap_or_else(|| "预览工作区".to_owned()),
            "/srv/app".to_owned(),
            vec![
                "logs".to_owned(),
                "deploy".to_owned(),
                "compose.yaml".to_owned(),
                "README.md".to_owned(),
            ],
            true,
            window,
            cx,
        );
        self.file_tools_dialog = Some(dialog);
        self.model.activity = "文件工具正在预览模式中展示".to_owned();
        cx.notify();
    }

    pub(super) fn close_file_tools(&mut self, cx: &mut Context<Self>) {
        if self
            .file_tools_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.busy)
        {
            return;
        }
        self.file_tools_dialog = None;
        cx.notify();
    }

    pub(super) fn set_file_tools_tab(&mut self, tab: FileToolsTab, cx: &mut Context<Self>) {
        let Some(dialog) = self.file_tools_dialog.as_mut() else {
            return;
        };
        if dialog.busy {
            return;
        }
        dialog.tab = tab;
        dialog.error = None;
        dialog.status = None;
        cx.notify();
    }

    pub(super) fn set_file_tools_search_kind(
        &mut self,
        kind: Option<RemoteSearchEntryKind>,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.file_tools_dialog.as_mut() else {
            return;
        };
        dialog.search_kind = kind;
        cx.notify();
    }

    pub(super) fn toggle_file_tools_rename_entry(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(dialog) = self.file_tools_dialog.as_mut() else {
            return;
        };
        if dialog.busy {
            return;
        }
        toggle_selected(&mut dialog.rename_selected, name);
        dialog.rename_plan = None;
        dialog.rename_preview_rule = None;
        dialog.rename_confirming = false;
        cx.notify();
    }

    pub(super) fn toggle_file_tools_archive_entry(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(dialog) = self.file_tools_dialog.as_mut() else {
            return;
        };
        if dialog.busy {
            return;
        }
        toggle_selected(&mut dialog.archive_selected, name);
        cx.notify();
    }

    pub(super) fn toggle_file_tools_rename_regex(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.rename_regex = !dialog.rename_regex;
            dialog.rename_plan = None;
            dialog.rename_preview_rule = None;
            dialog.rename_confirming = false;
            cx.notify();
        }
    }

    pub(super) fn toggle_file_tools_rename_replace_all(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.rename_replace_all = !dialog.rename_replace_all;
            dialog.rename_plan = None;
            dialog.rename_preview_rule = None;
            dialog.rename_confirming = false;
            cx.notify();
        }
    }

    pub(super) fn set_file_tools_archive_format(
        &mut self,
        format: ArchiveFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.file_tools_dialog.as_mut() else {
            return;
        };
        if dialog.busy {
            return;
        }
        dialog.archive_format = format;
        dialog.archive_members.clear();
        let path = join_remote_path(
            &dialog.directory,
            match format {
                ArchiveFormat::Zip => "archive.zip",
                ArchiveFormat::Tar => "archive.tar",
                ArchiveFormat::TarGz => "archive.tar.gz",
            },
        );
        dialog
            .archive_path
            .update(cx, |state, cx| state.set_value(path, window, cx));
        cx.notify();
    }
}

impl FileToolsDialog {
    fn new(
        node_id: String,
        node_name: String,
        directory: String,
        entries: Vec<String>,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<OrbitShell>,
    ) -> Self {
        let search_keyword = new_file_tools_input(window, cx, "按名称关键词过滤…");
        let search_min_size = new_file_tools_input(window, cx, "最小大小（字节）");
        let search_max_size = new_file_tools_input(window, cx, "最大大小（字节）");
        let search_depth = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("最大深度 1–64")
                .default_value("16")
        });
        let rename_find = new_file_tools_input(window, cx, "查找，例如 IMG_");
        let rename_replace = new_file_tools_input(window, cx, "替换，例如 photo-$1");
        let rename_prefix = new_file_tools_input(window, cx, "前缀，可用 {n}");
        let rename_suffix = new_file_tools_input(window, cx, "后缀，可用 {name}/{n}");
        let download_url = new_file_tools_input(window, cx, "HTTP(S) 下载地址");
        let download_filename = new_file_tools_input(window, cx, "保存文件名（留空自动生成）");
        let archive_path = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("归档绝对路径");
            state.set_value(join_remote_path(&directory, "archive.tar.gz"), window, cx);
            state
        });
        let extract_destination = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("解压目标绝对路径");
            state.set_value(join_remote_path(&directory, "extracted"), window, cx);
            state
        });
        Self {
            node_id,
            node_name,
            directory,
            preview,
            tab: FileToolsTab::Search,
            busy: false,
            error: None,
            status: if preview {
                Some("预览模式仅展示布局；连接真实工作区后可执行远端文件工具。".to_owned())
            } else {
                None
            },
            search_keyword,
            search_min_size,
            search_max_size,
            search_depth,
            search_kind: None,
            search_results: Vec::new(),
            last_search_query: None,
            rename_find,
            rename_replace,
            rename_prefix,
            rename_suffix,
            rename_regex: false,
            rename_replace_all: true,
            rename_entries: entries.clone(),
            rename_selected: entries.clone(),
            rename_plan: None,
            rename_preview_rule: None,
            rename_confirming: false,
            download_url,
            download_filename,
            archive_format: ArchiveFormat::TarGz,
            archive_entries: entries.clone(),
            archive_selected: entries,
            archive_path,
            extract_destination,
            archive_members: Vec::new(),
        }
    }
}

fn toggle_selected(selected: &mut Vec<String>, name: String) {
    if let Some(index) = selected.iter().position(|existing| *existing == name) {
        selected.remove(index);
    } else {
        selected.push(name);
    }
}

fn new_file_tools_input(
    window: &mut Window,
    cx: &mut Context<OrbitShell>,
    placeholder: &'static str,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

impl OrbitShell {
    pub(super) fn search_file_tools(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.file_tools_dialog.as_ref() else {
            return;
        };
        if dialog.preview || dialog.busy {
            return;
        }
        let query = match build_file_tools_search_query(dialog, cx) {
            Ok(query) => query,
            Err(message) => {
                self.set_file_tools_error(message, cx);
                return;
            }
        };
        let node_id = dialog.node_id.clone();
        let query_for_task = query.clone();
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some("正在递归搜索远端目录…".to_owned());
        }
        self.model.activity = "正在递归搜索远端文件…".to_owned();
        cx.notify();
        let task_node = node_id.clone();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.search_remote_files_blocking(&task_node, query_for_task) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(dialog) = this.file_tools_dialog.as_mut() else {
                    return;
                };
                if dialog.node_id != node_id {
                    return;
                }
                dialog.busy = false;
                match result {
                    Ok(entries) => {
                        let count = entries.len();
                        dialog.search_results = entries;
                        dialog.last_search_query = Some(query);
                        dialog.error = None;
                        dialog.status = Some(if count == 0 {
                            "没有匹配的远端文件".to_owned()
                        } else {
                            format!("搜索完成 · {count} 项")
                        });
                        this.model.activity = format!("远端文件搜索完成 · {count} 项");
                    }
                    Err(error) => {
                        let message = format_file_tools_error("搜索失败", &error);
                        dialog.error = Some(message.clone());
                        dialog.status = None;
                        this.model.activity = message;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn export_file_tools_search(
        &mut self,
        format: FileSearchExportFormat,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.file_tools_dialog.as_ref() else {
            return;
        };
        if dialog.preview || dialog.busy {
            return;
        }
        let Some(query) = dialog.last_search_query.clone() else {
            self.set_file_tools_error("请先执行一次搜索再导出".to_owned(), cx);
            return;
        };
        let node_id = dialog.node_id.clone();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择搜索结果导出目录".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(directory) = paths.pop() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let Some(runtime) = this.open_runtime() else {
                    return;
                };
                if let Some(dialog) = this.file_tools_dialog.as_mut() {
                    if dialog.busy {
                        return;
                    }
                    dialog.busy = true;
                    dialog.error = None;
                    dialog.status = Some("正在导出搜索结果…".to_owned());
                }
                this.model.activity = "正在导出搜索结果…".to_owned();
                cx.notify();
                let task_node = node_id.clone();
                let task_dir = directory.clone();
                let task_query = query.clone();
                let task = cx.background_executor().spawn(async move {
                    runtime.export_remote_search_blocking(&task_node, task_query, format, &task_dir)
                });
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    let _ = this.update(cx, |this, cx| {
                        let mapped = result.map(|path| format!("已导出到 {}", path.display()));
                        this.finish_file_tools_action(node_id, None, mapped, false, cx);
                    });
                })
                .detach();
            });
        })
        .detach();
    }

    pub(super) fn preview_file_tools_rename(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.file_tools_dialog.as_ref() else {
            return;
        };
        if dialog.preview || dialog.busy {
            return;
        }
        if dialog.rename_selected.is_empty() {
            self.set_file_tools_error("请至少选择一个要重命名的远程文件".to_owned(), cx);
            return;
        }
        let rule = match build_file_tools_rename_rule(dialog, cx) {
            Ok(rule) => rule,
            Err(message) => {
                self.set_file_tools_error(message, cx);
                return;
            }
        };
        let node_id = dialog.node_id.clone();
        let directory = dialog.directory.clone();
        let names = dialog.rename_selected.clone();
        let names_for_task = names.clone();
        let rule_for_task = rule.clone();
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some("正在计算重命名预览…".to_owned());
            dialog.rename_plan = None;
            dialog.rename_preview_rule = None;
            dialog.rename_confirming = false;
        }
        cx.notify();
        let task_node = node_id.clone();
        let task_directory = directory.clone();
        let task = cx.background_executor().spawn(async move {
            runtime.plan_remote_batch_rename_blocking(
                &task_node,
                &task_directory,
                &names_for_task,
                &rule_for_task,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(dialog) = this.file_tools_dialog.as_mut() else {
                    return;
                };
                if dialog.node_id != node_id {
                    return;
                }
                dialog.busy = false;
                match result {
                    Ok(plan) => {
                        let changed = plan.items.iter().filter(|item| item.changed).count();
                        let conflicts = plan.conflicts.len();
                        dialog.status = Some(if conflicts > 0 {
                            format!("预览完成 · 变更 {changed} 项 · 冲突 {conflicts} 项")
                        } else if changed == 0 {
                            "预览完成 · 没有名称发生变化".to_owned()
                        } else {
                            format!("预览完成 · 将修改 {changed} 项，可确认执行")
                        });
                        dialog.rename_plan = Some(plan);
                        dialog.rename_preview_rule = Some((names, rule));
                        dialog.error = None;
                        this.model.activity = dialog
                            .status
                            .clone()
                            .unwrap_or_else(|| "批量重命名预览完成".to_owned());
                    }
                    Err(error) => {
                        let message = format_file_tools_error("重命名预览失败", &error);
                        dialog.error = Some(message.clone());
                        dialog.status = None;
                        this.model.activity = message;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn request_file_tools_rename_execution(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.file_tools_dialog.as_ref() else {
            return;
        };
        if dialog.preview || dialog.busy {
            return;
        }
        let Some(plan) = dialog.rename_plan.as_ref() else {
            return;
        };
        if !plan.is_valid() || !plan.items.iter().any(|item| item.changed) {
            return;
        }
        let current_rule = match build_file_tools_rename_rule(dialog, cx) {
            Ok(rule) => rule,
            Err(message) => {
                self.set_file_tools_error(message, cx);
                return;
            }
        };
        let preview_matches = dialog
            .rename_preview_rule
            .as_ref()
            .is_some_and(|(names, rule)| *names == dialog.rename_selected && *rule == current_rule);
        if !preview_matches {
            self.set_file_tools_error("重命名条件已变化，请重新生成预览".to_owned(), cx);
            return;
        }
        let changed = plan.items.iter().filter(|item| item.changed).count();
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.rename_confirming = true;
            dialog.status = Some(format!(
                "请再次确认：即将重命名 {} 项，操作不会覆盖已存在的目标",
                changed
            ));
        }
        cx.notify();
    }

    pub(super) fn execute_file_tools_rename(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.file_tools_dialog.as_ref() else {
            return;
        };
        if dialog.preview || dialog.busy || !dialog.rename_confirming {
            return;
        }
        let Some(plan) = dialog.rename_plan.clone() else {
            return;
        };
        if !plan.is_valid() {
            return;
        }
        let node_id = dialog.node_id.clone();
        let directory = dialog.directory.clone();
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some("正在执行批量重命名…".to_owned());
            dialog.rename_confirming = false;
        }
        cx.notify();
        let task_node = node_id.clone();
        let task_plan = plan.clone();
        let task = cx.background_executor().spawn(async move {
            runtime
                .execute_remote_batch_rename_blocking(&task_node, &task_plan)
                .map(|count| format!("已重命名 {count} 项"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_file_tools_action(
                    node_id.clone(),
                    Some(directory.clone()),
                    result,
                    true,
                    cx,
                );
                if let Some(dialog) = this.file_tools_dialog.as_mut() {
                    dialog.rename_plan = None;
                    dialog.rename_preview_rule = None;
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn build_file_tools_search_query(
    dialog: &FileToolsDialog,
    cx: &App,
) -> Result<RemoteSearchQuery, String> {
    let mut query = RemoteSearchQuery::new(dialog.directory.clone());
    query.keyword = dialog.search_keyword.read(cx).value().trim().to_owned();
    query.kind = dialog.search_kind;
    query.min_size =
        parse_optional_u64(dialog.search_min_size.read(cx).value().as_ref(), "最小大小")?;
    query.max_size =
        parse_optional_u64(dialog.search_max_size.read(cx).value().as_ref(), "最大大小")?;
    let depth = dialog.search_depth.read(cx).value().trim().to_owned();
    query.max_depth = if depth.is_empty() {
        16
    } else {
        depth
            .parse::<usize>()
            .map_err(|_| "最大深度必须是 1–64 的整数".to_owned())?
    };
    Ok(query)
}

fn parse_optional_u64(value: &str, label: &str) -> Result<Option<u64>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    value
        .parse::<u64>()
        .map(Some)
        .map_err(|_| format!("{label}必须是非负整数（字节）"))
}

fn build_file_tools_rename_rule(
    dialog: &FileToolsDialog,
    cx: &App,
) -> Result<BatchRenameRule, String> {
    Ok(BatchRenameRule {
        regex: dialog.rename_regex,
        find: dialog.rename_find.read(cx).value().trim().to_owned(),
        replace: dialog.rename_replace.read(cx).value().to_string(),
        replace_all: dialog.rename_replace_all,
        prefix: dialog.rename_prefix.read(cx).value().to_string(),
        suffix: dialog.rename_suffix.read(cx).value().to_string(),
        start_number: 1,
        number_width: 1,
    })
}

impl OrbitShell {
    pub(super) fn download_file_tools_url(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.file_tools_dialog.as_ref() else {
            return;
        };
        if dialog.preview || dialog.busy {
            return;
        }
        let request = RemoteDownloadRequest {
            url: dialog.download_url.read(cx).value().trim().to_owned(),
            directory: dialog.directory.clone(),
            filename: dialog.download_filename.read(cx).value().trim().to_owned(),
        };
        if request.url.is_empty() {
            self.set_file_tools_error("请输入 HTTP(S) 下载地址".to_owned(), cx);
            return;
        }
        let node_id = dialog.node_id.clone();
        let directory = dialog.directory.clone();
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some("正在从远端服务器下载 URL…".to_owned());
        }
        cx.notify();
        let task_node = node_id.clone();
        let task = cx.background_executor().spawn(async move {
            runtime
                .download_remote_url_blocking(&task_node, request)
                .map(|outcome| format!("已下载到 {}", outcome.remote_path))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_file_tools_action(node_id, Some(directory), result, true, cx);
            });
        })
        .detach();
    }

    pub(super) fn compress_file_tools_archive(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.file_tools_dialog.as_ref() else {
            return;
        };
        if dialog.preview || dialog.busy {
            return;
        }
        if dialog.archive_selected.is_empty() {
            self.set_file_tools_error("请至少选择一个要压缩的目录或文件".to_owned(), cx);
            return;
        }
        let request = ArchiveCompressRequest {
            working_directory: dialog.directory.clone(),
            entries: dialog.archive_selected.clone(),
            archive_path: dialog.archive_path.read(cx).value().trim().to_owned(),
            format: dialog.archive_format,
        };
        let node_id = dialog.node_id.clone();
        let directory = dialog.directory.clone();
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some("正在创建归档…".to_owned());
        }
        cx.notify();
        let task_node = node_id.clone();
        let task = cx.background_executor().spawn(async move {
            runtime
                .compress_remote_archive_blocking(&task_node, request)
                .map(|path| format!("已创建归档 {path}"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_file_tools_action(node_id, Some(directory), result, true, cx);
            });
        })
        .detach();
    }

    pub(super) fn inspect_file_tools_archive(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.file_tools_dialog.as_ref() else {
            return;
        };
        if dialog.preview || dialog.busy {
            return;
        }
        let archive_path = dialog.archive_path.read(cx).value().trim().to_owned();
        if archive_path.is_empty() {
            self.set_file_tools_error("请输入要检查的归档路径".to_owned(), cx);
            return;
        }
        let node_id = dialog.node_id.clone();
        let format = dialog.archive_format;
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some("正在安全检查归档成员…".to_owned());
            dialog.archive_members.clear();
        }
        cx.notify();
        let task_node = node_id.clone();
        let task_path = archive_path.clone();
        let task = cx.background_executor().spawn(async move {
            runtime.inspect_remote_archive_blocking(&task_node, &task_path, format)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(dialog) = this.file_tools_dialog.as_mut() else {
                    return;
                };
                if dialog.node_id != node_id {
                    return;
                }
                dialog.busy = false;
                match result {
                    Ok(members) => {
                        let message = format!("归档检查通过 · {} 项", members.len());
                        dialog.error = None;
                        dialog.status = Some(message.clone());
                        dialog.archive_members = members;
                        this.model.activity = message;
                    }
                    Err(error) => {
                        let message = format_file_tools_error("归档检查失败", &error);
                        dialog.error = Some(message.clone());
                        dialog.status = None;
                        this.model.activity = message;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn extract_file_tools_archive(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.file_tools_dialog.as_ref() else {
            return;
        };
        if dialog.preview || dialog.busy {
            return;
        }
        let request = ArchiveExtractRequest {
            archive_path: dialog.archive_path.read(cx).value().trim().to_owned(),
            destination_directory: dialog
                .extract_destination
                .read(cx)
                .value()
                .trim()
                .to_owned(),
            format: dialog.archive_format,
        };
        if request.archive_path.is_empty() || request.destination_directory.is_empty() {
            self.set_file_tools_error("归档路径与解压目标都不能为空".to_owned(), cx);
            return;
        }
        let node_id = dialog.node_id.clone();
        let directory = dialog.directory.clone();
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some("正在校验归档并解压…".to_owned());
        }
        cx.notify();
        let task_node = node_id.clone();
        let destination = request.destination_directory.clone();
        let task = cx.background_executor().spawn(async move {
            runtime
                .extract_remote_archive_blocking(&task_node, request)
                .map(|count| format!("已安全解压 {count} 项到 {destination}"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_file_tools_action(node_id, Some(directory), result, true, cx);
            });
        })
        .detach();
    }

    fn set_file_tools_error(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            dialog.busy = false;
            dialog.error = Some(message.clone());
            dialog.status = None;
        }
        self.model.activity = message;
        cx.notify();
    }

    fn finish_file_tools_action(
        &mut self,
        node_id: String,
        directory: Option<String>,
        result: Result<String, RuntimeError>,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        let mut should_refresh = false;
        if let Some(dialog) = self.file_tools_dialog.as_mut() {
            if dialog.node_id != node_id {
                return;
            }
            dialog.busy = false;
            match result {
                Ok(message) => {
                    dialog.error = None;
                    dialog.status = Some(message.clone());
                    self.model.activity = message;
                    should_refresh = refresh && directory.is_some();
                }
                Err(error) => {
                    let message = format_file_tools_error("文件工具操作失败", &error);
                    dialog.error = Some(message.clone());
                    dialog.status = None;
                    self.model.activity = message;
                }
            }
        }
        if should_refresh && let Some(directory) = directory {
            self.load_files_directory(node_id, directory, cx);
        }
        cx.notify();
    }
}

fn format_file_tools_error(prefix: &str, error: &RuntimeError) -> String {
    format!("{prefix} ({}): {error}", error.code())
}

impl OrbitShell {
    pub(super) fn file_tools_overlay(
        &self,
        dialog: &FileToolsDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match dialog.tab {
            FileToolsTab::Search => self.file_tools_search_body(dialog, cx),
            FileToolsTab::Rename => self.file_tools_rename_body(dialog, cx),
            FileToolsTab::Download => self.file_tools_download_body(dialog, cx),
            FileToolsTab::Archive => self.file_tools_archive_body(dialog, cx),
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .id("file-tools-dialog")
                    .w(px(760.))
                    .max_w(px(900.))
                    .max_h(px(720.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .test_support()
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(10.))
                            .px(px(18.))
                            .py(px(14.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(IconName::Archive, theme::warning(), 34.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("文件工具"),
                                    )
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(format!(
                                                "{} · {}",
                                                dialog.node_name, dialog.directory
                                            )),
                                    ),
                            )
                            .child(
                                Button::new("file-tools-close")
                                    .ghost()
                                    .size(px(30.))
                                    .rounded(px(7.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_file_tools(cx);
                                    }))
                                    .child(theme::icon(IconName::X, 15., theme::text_muted())),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap(px(4.))
                            .px(px(16.))
                            .py(px(9.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .children(FileToolsTab::ALL.into_iter().map(|tab| {
                                let selected = dialog.tab == tab;
                                Button::new(format!("file-tools-tab-{}", tab.id()))
                                    .when(selected, |button| button.primary())
                                    .when(!selected, |button| button.ghost())
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_file_tools_tab(tab, cx);
                                    }))
                                    .label(tab.label())
                            })),
                    )
                    .when(dialog.preview, |this| {
                        this.child(div().px(px(16.)).pt(px(12.)).child(notice_banner(
                            theme::warning(),
                            IconName::Info,
                            "预览模式：搜索、重命名、下载与归档仅展示布局，不会访问远端主机。",
                        )))
                    })
                    .when_some(dialog.error.as_ref(), |this, error| {
                        this.child(div().px(px(16.)).pt(px(12.)).child(notice_banner(
                            theme::danger(),
                            IconName::CircleAlert,
                            error.clone(),
                        )))
                    })
                    .when_some(dialog.status.as_ref(), |this, status| {
                        this.child(div().px(px(16.)).pt(px(12.)).child(notice_banner(
                            theme::success(),
                            IconName::CircleCheck,
                            status.clone(),
                        )))
                    })
                    .child(
                        v_flex()
                            .id("file-tools-content")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .p(px(16.))
                            .gap(px(12.))
                            .child(body),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap(px(10.))
                            .px(px(16.))
                            .py(px(10.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child(if dialog.busy {
                                        "正在处理，请稍候…"
                                    } else if dialog.preview {
                                        "当前为预览工作区"
                                    } else {
                                        "所有写入均拒绝覆盖已有目标，并在完成后刷新目录"
                                    }),
                            )
                            .child(
                                Button::new("file-tools-done")
                                    .secondary()
                                    .h(px(30.))
                                    .px(px(14.))
                                    .rounded(px(7.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_file_tools(cx);
                                    }))
                                    .label("完成"),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn file_tools_search_body(
        &self,
        dialog: &FileToolsDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = dialog.preview || dialog.busy;
        let can_export =
            !disabled && dialog.last_search_query.is_some() && !dialog.search_results.is_empty();
        v_flex()
            .w_full()
            .gap(px(12.))
            .child(file_tools_input_field(
                "关键词",
                Input::new(&dialog.search_keyword)
                    .id("file-tools-search-keyword")
                    .w_full(),
            ))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .child(file_tools_compact_field(
                        "最小大小（字节）",
                        Input::new(&dialog.search_min_size)
                            .id("file-tools-search-min-size")
                            .w_full(),
                    ))
                    .child(file_tools_compact_field(
                        "最大大小（字节）",
                        Input::new(&dialog.search_max_size)
                            .id("file-tools-search-max-size")
                            .w_full(),
                    ))
                    .child(file_tools_compact_field(
                        "最大深度",
                        Input::new(&dialog.search_depth)
                            .id("file-tools-search-depth")
                            .w_full(),
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .w(px(54.))
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child("类型"),
                    )
                    .child(file_tools_toggle_button(
                        "file-tools-search-kind-all",
                        "全部",
                        dialog.search_kind.is_none(),
                        dialog.busy,
                        cx,
                    ))
                    .child(file_tools_toggle_button(
                        "file-tools-search-kind-file",
                        "文件",
                        dialog.search_kind == Some(RemoteSearchEntryKind::File),
                        dialog.busy,
                        cx,
                    ))
                    .child(file_tools_toggle_button(
                        "file-tools-search-kind-dir",
                        "目录",
                        dialog.search_kind == Some(RemoteSearchEntryKind::Directory),
                        dialog.busy,
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        Button::new("file-tools-search-run")
                            .primary()
                            .h(px(30.))
                            .px(px(13.))
                            .rounded(px(7.))
                            .disabled(disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.search_file_tools(cx);
                            }))
                            .label("开始搜索"),
                    )
                    .child(
                        Button::new("file-tools-search-export-json")
                            .outline()
                            .h(px(30.))
                            .px(px(11.))
                            .rounded(px(7.))
                            .disabled(!can_export)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.export_file_tools_search(FileSearchExportFormat::Json, cx);
                            }))
                            .label("导出 JSON"),
                    )
                    .child(
                        Button::new("file-tools-search-export-csv")
                            .outline()
                            .h(px(30.))
                            .px(px(11.))
                            .rounded(px(7.))
                            .disabled(!can_export)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.export_file_tools_search(FileSearchExportFormat::Csv, cx);
                            }))
                            .label("导出 CSV"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child(format!("{} 项结果", dialog.search_results.len())),
                    ),
            )
            .child(
                v_flex()
                    .id("file-tools-search-results")
                    .w_full()
                    .min_h(px(110.))
                    .max_h(px(260.))
                    .gap(px(5.))
                    .overflow_y_scroll()
                    .when(dialog.search_results.is_empty(), |this| {
                        this.child(
                            v_flex()
                                .py(px(26.))
                                .items_center()
                                .gap(px(6.))
                                .child(theme::icon(IconName::Search, 20., theme::text_faint()))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme::text_muted())
                                        .child("设置条件后开始递归搜索"),
                                ),
                        )
                    })
                    .children(dialog.search_results.iter().take(200).enumerate().map(
                        |(index, entry)| {
                            h_flex()
                                .id(format!("file-tools-search-result-{index}"))
                                .w_full()
                                .gap(px(8.))
                                .px(px(9.))
                                .py(px(6.))
                                .rounded(px(7.))
                                .bg(theme::surface_raised())
                                .border_1()
                                .border_color(theme::hairline_soft())
                                .child(theme::icon(
                                    match entry.kind {
                                        RemoteSearchEntryKind::File => IconName::File,
                                        RemoteSearchEntryKind::Directory => IconName::Folder,
                                        RemoteSearchEntryKind::Symlink => IconName::Link,
                                    },
                                    13.,
                                    theme::text_faint(),
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family("monospace")
                                        .text_size(px(11.))
                                        .text_color(theme::text_body())
                                        .child(entry.relative_path.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme::text_faint())
                                        .child(format_size(entry.size)),
                                )
                                .test_support()
                        },
                    )),
            )
            .into_any_element()
    }

    fn file_tools_rename_body(
        &self,
        dialog: &FileToolsDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = dialog.preview || dialog.busy;
        let changed = dialog
            .rename_plan
            .as_ref()
            .map(|plan| plan.items.iter().filter(|item| item.changed).count())
            .unwrap_or(0);
        let conflicts = dialog
            .rename_plan
            .as_ref()
            .map(|plan| plan.conflicts.len())
            .unwrap_or(0);
        v_flex()
            .w_full()
            .gap(px(12.))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .child(file_tools_compact_field(
                        "查找",
                        Input::new(&dialog.rename_find)
                            .id("file-tools-rename-find")
                            .w_full(),
                    ))
                    .child(file_tools_compact_field(
                        "替换（正则可用 $1）",
                        Input::new(&dialog.rename_replace)
                            .id("file-tools-rename-replace")
                            .w_full(),
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .child(file_tools_compact_field(
                        "前缀（{name} / {n}）",
                        Input::new(&dialog.rename_prefix)
                            .id("file-tools-rename-prefix")
                            .w_full(),
                    ))
                    .child(file_tools_compact_field(
                        "后缀（{name} / {n}）",
                        Input::new(&dialog.rename_suffix)
                            .id("file-tools-rename-suffix")
                            .w_full(),
                    )),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(file_tools_toggle_button(
                        "file-tools-rename-regex",
                        if dialog.rename_regex {
                            "正则：开"
                        } else {
                            "正则：关"
                        },
                        dialog.rename_regex,
                        dialog.busy,
                        cx,
                    ))
                    .child(file_tools_toggle_button(
                        "file-tools-rename-replace-all",
                        if dialog.rename_replace_all {
                            "替换全部：开"
                        } else {
                            "仅首个：开"
                        },
                        dialog.rename_replace_all,
                        dialog.busy,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child(format!("已选 {} 项", dialog.rename_selected.len())),
                    ),
            )
            .child(
                v_flex()
                    .id("file-tools-rename-entries")
                    .w_full()
                    .max_h(px(110.))
                    .gap(px(3.))
                    .overflow_y_scroll()
                    .children(dialog.rename_entries.iter().take(200).enumerate().map(
                        |(index, name)| {
                            let selected = dialog.rename_selected.contains(name);
                            let name_for_click = name.clone();
                            h_flex()
                                .id(format!("file-tools-rename-entry-{index}"))
                                .h(px(24.))
                                .px(px(7.))
                                .gap(px(7.))
                                .items_center()
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_file_tools_rename_entry(name_for_click.clone(), cx);
                                }))
                                .child(
                                    div()
                                        .size(px(13.))
                                        .rounded(px(3.))
                                        .border_1()
                                        .border_color(if selected {
                                            theme::accent()
                                        } else {
                                            theme::hairline()
                                        })
                                        .bg(if selected {
                                            theme::accent()
                                        } else {
                                            theme::surface()
                                        }),
                                )
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_size(px(10.5))
                                        .text_color(theme::text_body())
                                        .child(name.clone()),
                                )
                                .test_support()
                        },
                    )),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        Button::new("file-tools-rename-preview")
                            .primary()
                            .h(px(30.))
                            .px(px(13.))
                            .rounded(px(7.))
                            .disabled(disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.preview_file_tools_rename(cx);
                            }))
                            .label("生成预览"),
                    )
                    .when(dialog.rename_plan.is_some(), |this| {
                        this.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if conflicts > 0 {
                                    theme::danger()
                                } else {
                                    theme::text_faint()
                                })
                                .child(format!("变更 {changed} 项 · 冲突 {conflicts} 项")),
                        )
                    }),
            )
            .when_some(dialog.rename_plan.as_ref(), |this, plan| {
                this.child(
                    v_flex()
                        .id("file-tools-rename-preview-list")
                        .w_full()
                        .max_h(px(150.))
                        .overflow_y_scroll()
                        .gap(px(4.))
                        .children(
                            plan.items
                                .iter()
                                .take(200)
                                .enumerate()
                                .filter(|(_, item)| item.changed)
                                .map(|(index, item)| {
                                    h_flex()
                                        .id(format!("file-tools-rename-preview-{index}"))
                                        .w_full()
                                        .gap(px(7.))
                                        .px(px(8.))
                                        .py(px(5.))
                                        .rounded(px(6.))
                                        .bg(theme::surface_raised())
                                        .font_family("monospace")
                                        .text_size(px(10.5))
                                        .text_color(theme::text_body())
                                        .child(
                                            div()
                                                .flex_1()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(item.source.clone()),
                                        )
                                        .child(theme::icon(
                                            IconName::ArrowRight,
                                            12.,
                                            theme::text_faint(),
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(item.target.clone()),
                                        )
                                        .test_support()
                                }),
                        )
                        .when(changed == 0 && plan.conflicts.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme::text_muted())
                                    .child("没有名称发生变化"),
                            )
                        })
                        .children(plan.conflicts.iter().enumerate().map(|(index, conflict)| {
                            h_flex()
                                .id(format!("file-tools-rename-conflict-{index}"))
                                .w_full()
                                .gap(px(7.))
                                .px(px(8.))
                                .py(px(5.))
                                .rounded(px(6.))
                                .bg(theme::danger().opacity(0.08))
                                .child(theme::icon(IconName::CircleAlert, 12., theme::danger()))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(10.5))
                                        .text_color(theme::danger())
                                        .child(format!(
                                            "{} → {}：{}",
                                            conflict.source, conflict.target, conflict.reason
                                        )),
                                )
                                .test_support()
                        })),
                )
            })
            .when(
                dialog.rename_plan.as_ref().is_some_and(|plan| {
                    plan.is_valid() && plan.items.iter().any(|item| item.changed)
                }),
                |this| {
                    this.child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                Button::new("file-tools-rename-execute")
                                    .outline()
                                    .h(px(30.))
                                    .px(px(12.))
                                    .rounded(px(7.))
                                    .disabled(disabled || dialog.rename_confirming)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.request_file_tools_rename_execution(cx);
                                    }))
                                    .label(format!("确认执行 {changed} 项")),
                            )
                            .when(dialog.rename_confirming, |this| {
                                this.child(
                                    Button::new("file-tools-rename-execute-confirm")
                                        .primary()
                                        .h(px(30.))
                                        .px(px(12.))
                                        .rounded(px(7.))
                                        .disabled(disabled)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.execute_file_tools_rename(cx);
                                        }))
                                        .label("再次确认并执行"),
                                )
                            }),
                    )
                },
            )
            .into_any_element()
    }

    fn file_tools_download_body(
        &self,
        dialog: &FileToolsDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = dialog.preview || dialog.busy;
        v_flex()
            .w_full()
            .gap(px(12.))
            .child(file_tools_input_field(
                "下载 URL",
                Input::new(&dialog.download_url)
                    .id("file-tools-download-url")
                    .w_full(),
            ))
            .child(file_tools_input_field(
                "文件名（可选）",
                Input::new(&dialog.download_filename)
                    .id("file-tools-download-filename")
                    .w_full(),
            ))
            .child(notice_banner(
                theme::text_faint(),
                IconName::Info,
                format!(
                    "文件将保存到 {}；仅允许 HTTP/HTTPS，拒绝内嵌凭据与覆盖已有文件。",
                    dialog.directory
                ),
            ))
            .child(
                Button::new("file-tools-download-run")
                    .primary()
                    .h(px(30.))
                    .px(px(13.))
                    .rounded(px(7.))
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.download_file_tools_url(cx);
                    }))
                    .label("开始下载"),
            )
            .into_any_element()
    }

    fn file_tools_archive_body(
        &self,
        dialog: &FileToolsDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = dialog.preview || dialog.busy;
        v_flex()
            .w_full()
            .gap(px(12.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .w(px(54.))
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child("格式"),
                    )
                    .children(
                        [
                            (ArchiveFormat::Zip, "ZIP", "file-tools-archive-format-zip"),
                            (ArchiveFormat::Tar, "TAR", "file-tools-archive-format-tar"),
                            (
                                ArchiveFormat::TarGz,
                                "TAR.GZ",
                                "file-tools-archive-format-targz",
                            ),
                        ]
                        .into_iter()
                        .map(|(format, label, id)| {
                            Button::new(id)
                                .when(dialog.archive_format == format, |button| button.primary())
                                .when(dialog.archive_format != format, |button| button.ghost())
                                .h(px(26.))
                                .px(px(9.))
                                .rounded(px(6.))
                                .disabled(dialog.busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.set_file_tools_archive_format(format, window, cx);
                                }))
                                .label(label)
                        }),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child(format!("已选 {} 项", dialog.archive_selected.len())),
                    ),
            )
            .child(
                v_flex()
                    .id("file-tools-archive-entries")
                    .w_full()
                    .max_h(px(88.))
                    .gap(px(3.))
                    .overflow_y_scroll()
                    .children(dialog.archive_entries.iter().take(200).enumerate().map(
                        |(index, name)| {
                            let selected = dialog.archive_selected.contains(name);
                            let name_for_click = name.clone();
                            h_flex()
                                .id(format!("file-tools-archive-entry-{index}"))
                                .h(px(23.))
                                .px(px(7.))
                                .gap(px(7.))
                                .items_center()
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_file_tools_archive_entry(
                                        name_for_click.clone(),
                                        cx,
                                    );
                                }))
                                .child(
                                    div()
                                        .size(px(13.))
                                        .rounded(px(3.))
                                        .border_1()
                                        .border_color(if selected {
                                            theme::accent()
                                        } else {
                                            theme::hairline()
                                        })
                                        .bg(if selected {
                                            theme::accent()
                                        } else {
                                            theme::surface()
                                        }),
                                )
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_size(px(10.5))
                                        .text_color(theme::text_body())
                                        .child(name.clone()),
                                )
                                .test_support()
                        },
                    )),
            )
            .child(file_tools_input_field(
                "归档路径",
                Input::new(&dialog.archive_path)
                    .id("file-tools-archive-path")
                    .w_full(),
            ))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        Button::new("file-tools-archive-compress")
                            .primary()
                            .h(px(30.))
                            .px(px(12.))
                            .rounded(px(7.))
                            .disabled(disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.compress_file_tools_archive(cx);
                            }))
                            .label("创建归档"),
                    )
                    .child(
                        Button::new("file-tools-archive-inspect")
                            .outline()
                            .h(px(30.))
                            .px(px(12.))
                            .rounded(px(7.))
                            .disabled(disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspect_file_tools_archive(cx);
                            }))
                            .label("安全检查"),
                    ),
            )
            .when(!dialog.archive_members.is_empty(), |this| {
                this.child(
                    v_flex()
                        .id("file-tools-archive-members")
                        .w_full()
                        .max_h(px(90.))
                        .overflow_y_scroll()
                        .gap(px(3.))
                        .children(dialog.archive_members.iter().take(200).enumerate().map(
                            |(index, member)| {
                                div()
                                    .id(format!("file-tools-archive-member-{index}"))
                                    .w_full()
                                    .px(px(8.))
                                    .py(px(4.))
                                    .rounded(px(5.))
                                    .bg(theme::surface_raised())
                                    .font_family("monospace")
                                    .text_size(px(10.5))
                                    .text_color(theme::text_body())
                                    .child(member.clone())
                                    .test_support()
                            },
                        )),
                )
            })
            .child(file_tools_input_field(
                "解压目标（必须不存在）",
                Input::new(&dialog.extract_destination)
                    .id("file-tools-extract-destination")
                    .w_full(),
            ))
            .child(
                Button::new("file-tools-archive-extract")
                    .outline()
                    .h(px(30.))
                    .px(px(12.))
                    .rounded(px(7.))
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.extract_file_tools_archive(cx);
                    }))
                    .label("安全解压"),
            )
            .into_any_element()
    }
}

fn file_tools_input_field(label: &'static str, input: impl IntoElement) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child(label),
        )
        .child(input)
        .into_any_element()
}

fn file_tools_compact_field(label: &'static str, input: impl IntoElement) -> AnyElement {
    v_flex()
        .flex_1()
        .min_w(px(0.))
        .gap(px(4.))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child(label),
        )
        .child(input)
        .into_any_element()
}

fn file_tools_toggle_button(
    id: &'static str,
    label: &'static str,
    selected: bool,
    busy: bool,
    cx: &mut Context<OrbitShell>,
) -> AnyElement {
    let id_for_click = id.to_owned();
    Button::new(id)
        .when(selected, |button| button.primary())
        .when(!selected, |button| button.ghost())
        .h(px(26.))
        .px(px(9.))
        .rounded(px(6.))
        .disabled(busy)
        .on_click(
            cx.listener(move |this, _, _, cx| match id_for_click.as_str() {
                "file-tools-search-kind-all" => this.set_file_tools_search_kind(None, cx),
                "file-tools-search-kind-file" => {
                    this.set_file_tools_search_kind(Some(RemoteSearchEntryKind::File), cx)
                }
                "file-tools-search-kind-dir" => {
                    this.set_file_tools_search_kind(Some(RemoteSearchEntryKind::Directory), cx)
                }
                "file-tools-rename-regex" => this.toggle_file_tools_rename_regex(cx),
                "file-tools-rename-replace-all" => this.toggle_file_tools_rename_replace_all(cx),
                _ => {}
            }),
        )
        .label(label)
        .into_any_element()
}
