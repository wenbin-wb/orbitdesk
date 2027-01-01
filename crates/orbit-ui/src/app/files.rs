//! 文件工作台：SFTP 目录浏览、上传/下载与内置文本编辑器。

use super::*;

impl OrbitShell {
    pub(super) fn open_files_for_selected(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.model.selected().cloned() else {
            return;
        };
        if !node.is_online() {
            self.model.activity = format!("{} 当前离线，无法浏览远程文件", node.name);
            cx.notify();
            return;
        }
        if !self.is_runtime_open() {
            return;
        }
        if let Some(browser) = self.file_browser.as_ref()
            && browser.node_id == node.id
            && !browser.loading
            && browser.error.is_none()
            && !browser.path.is_empty()
        {
            return;
        }
        if let Some(previous) = self.file_browser.as_ref()
            && previous.node_id != node.id
        {
            for task in &previous.uploads {
                if matches!(
                    task.status,
                    UploadTaskStatus::Uploading | UploadTaskStatus::Queued
                ) {
                    task.cancel.cancel();
                }
            }
        }
        if self
            .file_editor
            .as_ref()
            .is_some_and(|editor| editor.node_id != node.id)
        {
            self.file_editor = None;
        }
        if self
            .hex_viewer
            .as_ref()
            .is_some_and(|viewer| viewer.node_id != node.id)
        {
            self.hex_viewer = None;
        }
        self.file_browser = Some(FileBrowser {
            node_id: node.id.clone(),
            node_name: node.name.clone(),
            path: String::new(),
            parent: None,
            entries: Vec::new(),
            loading: true,
            error: None,
            status: None,
            busy: None,
            uploads: Vec::new(),
            next_upload_id: 1,
            active_upload: None,
            file_action: None,
            clipboard: None,
            sort: FileSort::Name,
            bookmarks: Vec::new(),
            recent_directories: Vec::new(),
            navigation_loaded: false,
        });
        self.model.activity = format!("正在读取 {} 的文件目录…", node.name);
        self.load_files_directory(node.id.clone(), ".".to_owned(), cx);
        self.load_file_navigation(node.id, cx);
        cx.notify();
    }

    pub(super) fn load_files_directory(
        &mut self,
        node_id: String,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        if let Some(browser) = self.file_browser.as_mut() {
            if browser.node_id != node_id {
                return;
            }
            browser.loading = true;
            browser.error = None;
            browser.status = None;
        }
        let task_node_id = node_id.clone();
        let expected_id = node_id;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.list_sftp_directory_blocking(&task_node_id, &path) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let mut persist_node = None;
            let _ = this.update(cx, |this, cx| {
                let Some(browser) = this.file_browser.as_mut() else {
                    return;
                };
                if browser.node_id != expected_id {
                    return;
                }
                browser.loading = false;
                match result {
                    Ok(directory) => {
                        browser.path = directory.path;
                        browser.parent = directory.parent;
                        let mut entries = directory.entries;
                        sort_file_entries(&mut entries, browser.sort);
                        browser.entries = entries;
                        browser.error = None;
                        if browser.navigation_loaded
                            && remember_recent_directory(
                                &mut browser.recent_directories,
                                &browser.path,
                            )
                        {
                            persist_node = Some(expected_id.clone());
                        }
                        this.model.activity = format!(
                            "{} · {} · {} 项",
                            browser.node_name,
                            browser.path,
                            browser.entries.len()
                        );
                    }
                    Err(error) => {
                        let message = format!("无法读取目录 ({}): {error}", error.code());
                        browser.error = Some(message.clone());
                        this.model.activity =
                            format!("{} 文件浏览失败: {}", browser.node_name, message);
                    }
                }
                cx.notify();
            });
            let _ = this.update(cx, |this, cx| {
                this.start_next_upload(cx);
            });
            if let Some(node_id) = persist_node {
                let _ = this.update(cx, |this, cx| {
                    this.persist_file_navigation(node_id, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn refresh_files(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        let node_id = browser.node_id.clone();
        let path = if browser.path.is_empty() {
            ".".to_owned()
        } else {
            browser.path.clone()
        };
        self.load_files_directory(node_id, path, cx);
    }

    pub(super) fn cycle_file_sort(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        browser.sort = browser.sort.next();
        sort_file_entries(&mut browser.entries, browser.sort);
        let message = format!("文件已按{}排序", browser.sort.label());
        browser.status = Some(message.clone());
        self.model.activity = message;
        cx.notify();
    }

    fn load_file_navigation(&mut self, node_id: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let task_node = node_id.clone();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.file_navigation_blocking(&task_node) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(browser) = this.file_browser.as_mut() else {
                    return;
                };
                if browser.node_id != node_id {
                    return;
                }
                browser.navigation_loaded = true;
                match result {
                    Ok(state) => {
                        browser.bookmarks = state.bookmarks;
                        browser.recent_directories = state.recent;
                        let current = browser.path.clone();
                        if !current.is_empty()
                            && remember_recent_directory(&mut browser.recent_directories, &current)
                        {
                            this.persist_file_navigation(node_id, cx);
                        }
                    }
                    Err(error) => {
                        browser.error =
                            Some(format!("无法读取目录收藏 ({}): {error}", error.code()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn persist_file_navigation(&mut self, node_id: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.node_id != node_id {
            return;
        }
        let state = FileNavigationState {
            bookmarks: browser.bookmarks.clone(),
            recent: browser.recent_directories.clone(),
        };
        let task_node = node_id.clone();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.save_file_navigation_blocking(&task_node, state) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    if let Some(browser) = this.file_browser.as_mut()
                        && browser.node_id == node_id
                    {
                        browser.error =
                            Some(format!("无法保存目录收藏 ({}): {error}", error.code()));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn toggle_current_directory_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.path.is_empty() {
            return;
        }
        let path = browser.path.clone();
        let removed = browser
            .bookmarks
            .iter()
            .position(|bookmark| bookmark == &path)
            .map(|index| browser.bookmarks.remove(index))
            .is_some();
        if !removed {
            browser.bookmarks.insert(0, path.clone());
            browser.bookmarks.truncate(32);
        }
        let message = if removed {
            format!("已取消收藏 {path}")
        } else {
            format!("已收藏 {path}")
        };
        browser.status = Some(message.clone());
        self.model.activity = message;
        let node_id = browser.node_id.clone();
        cx.notify();
        self.persist_file_navigation(node_id, cx);
    }

    pub(super) fn open_bookmarked_directory(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        let node_id = browser.node_id.clone();
        self.load_files_directory(node_id, path, cx);
    }

    pub(super) fn enter_files_dir(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        let node_id = browser.node_id.clone();
        self.load_files_directory(node_id, path, cx);
    }

    pub(super) fn go_up_files(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        let Some(parent) = browser.parent.clone() else {
            return;
        };
        let node_id = browser.node_id.clone();
        self.load_files_directory(node_id, parent, cx);
    }

    pub(super) fn copy_file_entry(&mut self, entry: SftpEntry, cx: &mut Context<Self>) {
        self.set_file_clipboard(entry, FileClipboardMode::Copy, cx);
    }

    pub(super) fn cut_file_entry(&mut self, entry: SftpEntry, cx: &mut Context<Self>) {
        self.set_file_clipboard(entry, FileClipboardMode::Cut, cx);
    }

    fn set_file_clipboard(
        &mut self,
        entry: SftpEntry,
        mode: FileClipboardMode,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.loading
            || browser.file_action.is_some()
            || browser
                .clipboard
                .as_ref()
                .is_some_and(|clipboard| clipboard.busy)
        {
            return;
        }
        let action = match mode {
            FileClipboardMode::Copy => "已复制",
            FileClipboardMode::Cut => "已剪切",
        };
        let message = format!("{action} {}，进入目标目录后粘贴", entry.name);
        browser.clipboard = Some(FileClipboard {
            source: entry,
            mode,
            busy: false,
        });
        browser.error = None;
        browser.status = Some(message.clone());
        self.model.activity = message;
        cx.notify();
    }

    pub(super) fn clear_file_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser
            .clipboard
            .as_ref()
            .is_some_and(|clipboard| clipboard.busy)
        {
            return;
        }
        browser.clipboard = None;
        cx.notify();
    }

    pub(super) fn paste_file_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.loading || browser.file_action.is_some() {
            return;
        }
        let Some(clipboard) = browser.clipboard.as_mut() else {
            return;
        };
        if clipboard.busy {
            return;
        }
        let directory = browser.path.clone();
        let source = clipboard.source.clone();
        let mode = clipboard.mode;
        let target_name = match mode {
            FileClipboardMode::Copy => unique_remote_name(&browser.entries, &[], &source.name),
            FileClipboardMode::Cut => source.name.clone(),
        };
        let target = join_remote_path(&directory, &target_name);
        if mode == FileClipboardMode::Cut && target == source.path {
            browser.status = Some("项目已在当前目录".to_owned());
            cx.notify();
            return;
        }
        if mode == FileClipboardMode::Cut
            && browser
                .entries
                .iter()
                .any(|entry| entry.name == target_name)
        {
            let message = format!("目标目录已存在同名项目 {target_name}，未执行剪切");
            browser.error = Some(message.clone());
            browser.status = None;
            self.model.activity = message;
            cx.notify();
            return;
        }
        clipboard.busy = true;
        browser.error = None;
        let verb = match mode {
            FileClipboardMode::Copy => "复制",
            FileClipboardMode::Cut => "移动",
        };
        browser.status = Some(format!("正在{verb} {} → {target}…", source.name));
        self.model.activity = format!("正在{verb} {} → {target}", source.name);
        cx.notify();

        let node_id = browser.node_id.clone();
        let task_node = node_id.clone();
        let task_source = source.path.clone();
        let task_target = target.clone();
        let task = cx.background_executor().spawn(async move {
            match mode {
                FileClipboardMode::Copy => {
                    runtime.copy_sftp_entry_blocking(&task_node, &task_source, &task_target)
                }
                FileClipboardMode::Cut => {
                    runtime.rename_sftp_entry_blocking(&task_node, &task_source, &task_target)
                }
            }
        });
        let source_name = source.name.clone();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_file_paste(node_id, directory, source_name, mode, result, cx);
            });
        })
        .detach();
    }

    fn finish_file_paste(
        &mut self,
        node_id: String,
        directory: String,
        source_name: String,
        mode: FileClipboardMode,
        result: Result<String, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let mut refresh = None;
        let outcome = {
            let Some(browser) = self.file_browser.as_mut() else {
                return;
            };
            if browser.node_id != node_id {
                return;
            }
            if let Some(clipboard) = browser.clipboard.as_mut() {
                clipboard.busy = false;
            }
            match result {
                Ok(target) => {
                    let action = match mode {
                        FileClipboardMode::Copy => "已复制",
                        FileClipboardMode::Cut => "已移动",
                    };
                    if mode == FileClipboardMode::Cut {
                        browser.clipboard = None;
                    }
                    let message = format!("{action} {source_name} → {target}");
                    browser.status = Some(message.clone());
                    browser.error = None;
                    if browser.path == directory {
                        refresh = Some((node_id, directory));
                    }
                    message
                }
                Err(error) if error.code() == "SFTP_CONFLICT" => {
                    let message = format!("粘贴冲突：{error}");
                    browser.error = Some(message.clone());
                    browser.status = None;
                    message
                }
                Err(error) => {
                    let message = format!("粘贴失败 ({}): {error}", error.code());
                    browser.error = Some(message.clone());
                    browser.status = None;
                    message
                }
            }
        };
        self.model.activity = outcome;
        if let Some((node_id, directory)) = refresh {
            self.load_files_directory(node_id, directory, cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn download_and_open_file(&mut self, remote_path: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        let node_id = browser.node_id.clone();
        let node_name = browser.node_name.clone();
        let name = remote_path
            .rsplit('/')
            .next()
            .unwrap_or(&remote_path)
            .to_owned();
        browser.busy = Some(name.clone());
        browser.error = None;
        browser.status = Some(format!("正在下载 {name}…"));
        self.model.activity = format!("正在下载 {name}…");
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.download_sftp_file_blocking(&node_id, &remote_path) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(browser) = this.file_browser.as_mut() else {
                    return;
                };
                browser.busy = None;
                match result {
                    Ok(downloaded) => match open_with_default_app(&downloaded.local_path) {
                        Ok(()) => {
                            let message = format!(
                                "已下载 {name} · {}，并用本机应用打开",
                                format_size(downloaded.bytes)
                            );
                            browser.status = Some(message.clone());
                            this.model.activity = message;
                        }
                        Err(error) => {
                            let message = format!(
                                "已下载 {name} · {}，但打开本机应用失败: {error}",
                                format_size(downloaded.bytes)
                            );
                            browser.error = Some(message.clone());
                            this.model.activity = message;
                        }
                    },
                    Err(error) => {
                        let message = format!("下载失败 ({}): {error}", error.code());
                        browser.error = Some(message.clone());
                        browser.status = None;
                        this.model.activity = format!("{node_name} 文件下载失败: {message}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn pick_download_directory(&mut self, entry: SftpEntry, cx: &mut Context<Self>) {
        if !entry.is_dir {
            return;
        }
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || browser.busy.is_some() || !self.is_runtime_open() {
            return;
        }
        let node_id = browser.node_id.clone();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择递归下载目录的本地保存位置".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(parent) = paths.pop() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.start_download_directory(node_id, entry, parent, cx);
            });
        })
        .detach();
    }

    fn start_download_directory(
        &mut self,
        node_id: String,
        entry: SftpEntry,
        local_parent: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.node_id != node_id || browser.loading || browser.busy.is_some() {
            return;
        }
        let name = entry.name.clone();
        browser.busy = Some(name.clone());
        browser.error = None;
        browser.status = Some(format!("正在递归下载目录 {name}…"));
        self.model.activity = format!("正在递归下载 {name} → {}", local_parent.display());
        cx.notify();
        let task_node = node_id.clone();
        let task_path = entry.path;
        let task = cx.background_executor().spawn(async move {
            runtime.download_sftp_directory_blocking(&task_node, &task_path, &local_parent)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_download_directory(node_id, name, result, cx);
            });
        })
        .detach();
    }

    fn finish_download_directory(
        &mut self,
        node_id: String,
        name: String,
        result: Result<orbit_runtime::DownloadedDirectory, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.node_id != node_id {
            return;
        }
        if browser.busy.as_deref() == Some(name.as_str()) {
            browser.busy = None;
        }
        match result {
            Ok(downloaded) => {
                let message = format!(
                    "已下载目录 {name} · {} 文件 / {} 子目录 · {} → {}",
                    downloaded.files,
                    downloaded.directories,
                    format_size(downloaded.bytes),
                    downloaded.local_path.display()
                );
                browser.error = None;
                browser.status = Some(message.clone());
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("目录下载失败 ({}): {error}", error.code());
                browser.error = Some(message.clone());
                browser.status = None;
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    pub(super) fn handle_file_entry(
        &mut self,
        entry: SftpEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if entry.is_dir {
            self.enter_files_dir(entry.path, cx);
        } else if is_editable_text_file(&entry.name) {
            self.open_file_editor(entry, window, cx);
        } else {
            self.open_hex_viewer(entry, cx);
        }
    }

    pub(super) fn open_hex_viewer(&mut self, entry: SftpEntry, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if self.hex_viewer.as_ref().is_some_and(|viewer| {
            viewer.node_id == browser.node_id
                && viewer.path == entry.path
                && !viewer.loading
                && viewer.error.is_none()
        }) {
            return;
        }
        let node_id = browser.node_id.clone();
        let path = entry.path.clone();
        self.hex_viewer = Some(HexViewer {
            node_id: node_id.clone(),
            path: path.clone(),
            name: entry.name.clone(),
            loading: true,
            error: None,
            preview: None,
        });
        self.model.activity = format!("正在读取 {} 的十六进制预览…", entry.name);
        cx.notify();
        let task_node = node_id.clone();
        let task_path = path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.read_sftp_hex_preview_blocking(&task_node, &task_path) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_hex_viewer_load(node_id, path, result, cx);
            });
        })
        .detach();
    }

    fn finish_hex_viewer_load(
        &mut self,
        node_id: String,
        path: String,
        result: Result<HexPreview, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(viewer) = self.hex_viewer.as_mut() else {
            return;
        };
        if viewer.node_id != node_id || viewer.path != path {
            return;
        }
        viewer.loading = false;
        match result {
            Ok(preview) => {
                let message = format!(
                    "已读取 {} · {} · 显示 {} 字节",
                    viewer.name,
                    format_size(preview.total_size),
                    preview.bytes.len()
                );
                viewer.preview = Some(preview);
                viewer.error = None;
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("十六进制预览失败 ({}): {error}", error.code());
                viewer.preview = None;
                viewer.error = Some(message.clone());
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    pub(super) fn retry_hex_viewer(&mut self, cx: &mut Context<Self>) {
        let Some(viewer) = self.hex_viewer.as_ref() else {
            return;
        };
        let entry = SftpEntry {
            name: viewer.name.clone(),
            path: viewer.path.clone(),
            is_dir: false,
            is_symlink: false,
            size: 0,
            modified_ms: None,
            permissions: None,
        };
        self.open_hex_viewer(entry, cx);
    }

    pub(super) fn close_hex_viewer(&mut self, cx: &mut Context<Self>) {
        self.hex_viewer = None;
        cx.notify();
    }

    pub(super) fn download_hex_viewer_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.hex_viewer.as_ref().map(|viewer| viewer.path.clone()) else {
            return;
        };
        self.download_and_open_file(path, cx);
    }

    pub(super) fn open_file_editor(
        &mut self,
        entry: SftpEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some((node_id, path, name)) = self.file_browser.as_ref().map(|browser| {
            (
                browser.node_id.clone(),
                entry.path.clone(),
                entry.name.clone(),
            )
        }) else {
            return;
        };
        if let Some(editor) = self.file_editor.as_ref() {
            let same_file = editor.node_id == node_id
                && editor.path == path
                && !editor.loading
                && editor.error.is_none();
            if same_file {
                return;
            }
            let dirty =
                editor.revision.is_some() && editor.input.read(cx).value() != editor.original;
            if dirty {
                if let Some(editor) = self.file_editor.as_mut() {
                    editor.confirm_close = true;
                }
                self.model.activity = "当前文件有未保存修改，请先保存或关闭编辑器。".to_owned();
                cx.notify();
                return;
            }
        }
        let input = cx.new(|cx| EditorState::new(window, cx).searchable(true));
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(editor) = this.file_editor.as_mut() {
                    editor.confirm_close = false;
                }
                cx.notify();
            }
        });
        self.file_editor = Some(FileEditor {
            node_id: node_id.clone(),
            path: path.clone(),
            name: name.clone(),
            input,
            original: String::new(),
            revision: None,
            encoding: TextEncoding::Utf8,
            line_ending: LineEnding::Lf,
            save_as: None,
            loading: true,
            saving: false,
            error: None,
            conflict: false,
            status: Some(format!("正在打开 {name}…")),
            confirm_close: false,
            _subscription: subscription,
        });
        self.model.activity = format!("正在打开 {path}…");
        cx.notify();
        self.spawn_editor_load(runtime, node_id, path, window, cx);
    }

    pub(super) fn spawn_editor_load(
        &mut self,
        runtime: NativeRuntime,
        node_id: String,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task_node_id = node_id.clone();
        let task_path = path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.read_sftp_text_file_blocking(&task_node_id, &task_path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|window, app| {
                let _ = this.update(app, |shell, cx| {
                    shell.finish_editor_load(node_id, path, result, window, cx);
                });
            });
        })
        .detach();
    }

    pub(super) fn finish_editor_load(
        &mut self,
        node_id: String,
        path: String,
        result: Result<TextFile, RuntimeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = {
            let Some(editor) = self.file_editor.as_mut() else {
                return;
            };
            if editor.node_id != node_id || editor.path != path {
                return;
            }
            editor.loading = false;
            match result {
                Ok(file) => {
                    editor.original = file.content.clone();
                    editor.revision = Some(file.revision.clone());
                    editor.encoding = file.encoding;
                    editor.line_ending = file.line_ending;
                    editor.error = None;
                    editor.conflict = false;
                    editor.status = Some(format!(
                        "已加载 · {} · {} · {}",
                        format_size(file.revision.size),
                        file.encoding.label(),
                        file.line_ending.label()
                    ));
                    let input = editor.input.clone();
                    input.update(cx, |state, cx| {
                        state.set_value(file.content, window, cx);
                    });
                    input.update(cx, |state, cx| state.focus(window, cx));
                    format!(
                        "已打开 {path} · {} · {} · {}",
                        format_size(file.revision.size),
                        file.encoding.label(),
                        file.line_ending.label()
                    )
                }
                Err(error) => {
                    let message = format!("无法打开文本文件 ({}): {error}", error.code());
                    editor.error = Some(message.clone());
                    editor.status = None;
                    message
                }
            }
        };
        self.model.activity = outcome;
        cx.notify();
    }

    pub(super) fn reload_file_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        if editor.loading || editor.saving {
            return;
        }
        let node_id = editor.node_id.clone();
        let path = editor.path.clone();
        if let Some(editor) = self.file_editor.as_mut() {
            editor.loading = true;
            editor.error = None;
            editor.conflict = false;
            editor.confirm_close = false;
            editor.status = Some("正在重新加载…".to_owned());
        }
        self.model.activity = format!("正在重新加载 {path}…");
        cx.notify();
        self.spawn_editor_load(runtime, node_id, path, window, cx);
    }

    pub(super) fn save_file_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        if editor.loading || editor.saving {
            return;
        }
        let Some(revision) = editor.revision.clone() else {
            return;
        };
        let content = editor.input.read(cx).value().to_string();
        let node_id = editor.node_id.clone();
        let path = editor.path.clone();
        let name = editor.name.clone();
        let encoding = editor.encoding;
        let line_ending = editor.line_ending;
        if content == editor.original {
            if let Some(editor) = self.file_editor.as_mut() {
                editor.status = Some("没有需要保存的修改".to_owned());
            }
            cx.notify();
            return;
        }
        if let Some(editor) = self.file_editor.as_mut() {
            editor.saving = true;
            editor.error = None;
            editor.conflict = false;
            editor.confirm_close = false;
            editor.status = Some(format!("正在保存 {name}…"));
        }
        self.model.activity = format!("正在保存 {path}…");
        cx.notify();
        let task_node_id = node_id.clone();
        let task_path = path.clone();
        let task_content = content.clone();
        let task = cx.background_executor().spawn(async move {
            runtime.save_sftp_text_file_blocking(
                &task_node_id,
                &task_path,
                &task_content,
                Some(&revision),
                encoding,
                line_ending,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|window, app| {
                let _ = this.update(app, |shell, cx| {
                    shell.finish_editor_save(node_id, path, result, window, cx);
                });
            });
        })
        .detach();
    }

    pub(super) fn finish_editor_save(
        &mut self,
        node_id: String,
        path: String,
        result: Result<TextFile, RuntimeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = {
            let Some(editor) = self.file_editor.as_mut() else {
                return;
            };
            if editor.node_id != node_id || editor.path != path {
                return;
            }
            editor.saving = false;
            match result {
                Ok(saved) => {
                    editor.original = saved.content;
                    editor.revision = Some(saved.revision.clone());
                    editor.encoding = saved.encoding;
                    editor.line_ending = saved.line_ending;
                    editor.error = None;
                    editor.conflict = false;
                    editor.status = Some(format!(
                        "已保存 · {} · {} · {}",
                        format_size(saved.revision.size),
                        saved.encoding.label(),
                        saved.line_ending.label()
                    ));
                    format!(
                        "已保存 {path} · {} · {} · {}",
                        format_size(saved.revision.size),
                        saved.encoding.label(),
                        saved.line_ending.label()
                    )
                }
                Err(error) if error.code() == "SFTP_CONFLICT" => {
                    editor.conflict = true;
                    let message =
                        "远端文件在打开后已发生变化，未执行保存。重新加载将丢弃本地修改并读取最新内容。"
                            .to_owned();
                    editor.error = Some(message.clone());
                    editor.status = None;
                    message
                }
                Err(error) => {
                    let message = format!("保存失败 ({}): {error}", error.code());
                    editor.error = Some(message.clone());
                    editor.status = None;
                    message
                }
            }
        };
        self.model.activity = outcome;
        if let Some(editor) = self.file_editor.as_ref() {
            let input = editor.input.clone();
            input.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn open_editor_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        if editor.loading || editor.saving || editor.save_as.is_some() || editor.revision.is_none()
        {
            return;
        }
        let path = editor.path.clone();
        let input = cx
            .new(|cx| InputState::new(window, cx).placeholder("远端保存路径，例如 /etc/app.conf"));
        input.update(cx, |state, cx| state.set_value(path, window, cx));
        input.update(cx, |state, cx| state.focus(window, cx));
        if let Some(editor) = self.file_editor.as_mut() {
            editor.save_as = Some(SaveAsState {
                input,
                error: None,
                saving: false,
            });
            editor.confirm_close = false;
        }
        cx.notify();
    }

    pub(super) fn cancel_editor_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_mut() else {
            return;
        };
        editor.save_as = None;
        let input = editor.input.clone();
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn confirm_editor_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        let Some(save_as) = editor.save_as.as_ref() else {
            return;
        };
        if save_as.saving || editor.loading || editor.saving {
            return;
        }
        let target = save_as.input.read(cx).value().trim().to_owned();
        if target.is_empty() || target.ends_with('/') {
            if let Some(save_as) = self
                .file_editor
                .as_mut()
                .and_then(|editor| editor.save_as.as_mut())
            {
                save_as.error = Some("请输入完整的远端文件路径".to_owned());
            }
            cx.notify();
            return;
        }
        if target == editor.path {
            if let Some(save_as) = self
                .file_editor
                .as_mut()
                .and_then(|editor| editor.save_as.as_mut())
            {
                save_as.error = Some("目标路径与当前文件相同，请直接保存或输入新路径".to_owned());
            }
            cx.notify();
            return;
        }
        let content = editor.input.read(cx).value().to_string();
        let encoding = editor.encoding;
        let line_ending = editor.line_ending;
        let node_id = editor.node_id.clone();
        if let Some(save_as) = self
            .file_editor
            .as_mut()
            .and_then(|editor| editor.save_as.as_mut())
        {
            save_as.saving = true;
            save_as.error = None;
        }
        self.model.activity = format!("正在另存为 {target}…");
        cx.notify();
        let task_node_id = node_id.clone();
        let task_target = target.clone();
        let task_content = content.clone();
        let task = cx.background_executor().spawn(async move {
            runtime.save_sftp_text_file_blocking(
                &task_node_id,
                &task_target,
                &task_content,
                None,
                encoding,
                line_ending,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|window, app| {
                let _ = this.update(app, |shell, cx| {
                    shell.finish_editor_save_as(node_id, result, window, cx);
                });
            });
        })
        .detach();
    }

    pub(super) fn finish_editor_save_as(
        &mut self,
        node_id: String,
        result: Result<TextFile, RuntimeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut saved_message = None;
        {
            let Some(editor) = self.file_editor.as_mut() else {
                return;
            };
            if editor.node_id != node_id {
                return;
            }
            let Some(save_as) = editor.save_as.as_mut() else {
                return;
            };
            save_as.saving = false;
            match result {
                Ok(saved) => {
                    let name = saved
                        .path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&saved.path)
                        .to_owned();
                    let message = format!(
                        "已另存为 {} · {} · {} · {}",
                        saved.path,
                        format_size(saved.revision.size),
                        saved.encoding.label(),
                        saved.line_ending.label()
                    );
                    editor.path = saved.path;
                    editor.name = name;
                    editor.original = saved.content;
                    editor.revision = Some(saved.revision);
                    editor.encoding = saved.encoding;
                    editor.line_ending = saved.line_ending;
                    editor.error = None;
                    editor.conflict = false;
                    editor.status = Some(message.clone());
                    editor.save_as = None;
                    saved_message = Some(message);
                }
                Err(error) if error.code() == "SFTP_CONFLICT" => {
                    save_as.error = Some("目标路径已存在文件，另存为不会覆盖现有文件。".to_owned());
                }
                Err(error) => {
                    save_as.error = Some(format!("另存为失败 ({}): {error}", error.code()));
                }
            }
        }
        if let Some(message) = saved_message {
            self.model.activity = message;
            if self.file_browser.is_some() {
                self.refresh_files(cx);
            }
            if let Some(editor) = self.file_editor.as_ref() {
                let input = editor.input.clone();
                input.update(cx, |state, cx| state.focus(window, cx));
            }
        }
        cx.notify();
    }

    pub(super) fn request_close_file_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        let dirty = editor.input.read(cx).value() != editor.original;
        if dirty {
            if let Some(editor) = self.file_editor.as_mut() {
                editor.confirm_close = true;
            }
            cx.notify();
            return;
        }
        self.discard_file_editor(cx);
    }

    pub(super) fn cancel_close_file_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.file_editor.as_mut() {
            editor.confirm_close = false;
        }
        cx.notify();
    }

    pub(super) fn discard_file_editor(&mut self, cx: &mut Context<Self>) {
        self.file_editor = None;
        if self.file_browser.is_some() {
            self.refresh_files(cx);
        }
        cx.notify();
    }

    pub(super) fn pick_upload_file(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || !self.is_runtime_open() {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择要上传的文件（可多选）".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| this.enqueue_uploads(paths, cx));
        })
        .detach();
    }

    pub(super) fn pick_upload_folder(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || !self.is_runtime_open() {
            return;
        }
        let node_id = browser.node_id.clone();
        let directory = browser.path.clone();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择要递归上传的文件夹".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(root) = paths.pop() else {
                return;
            };
            let scan_root = root.clone();
            let task = cx
                .background_executor()
                .spawn(async move { scan_upload_folder(&scan_root) });
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_upload_folder_scan(node_id, directory, root, result, cx);
            });
        })
        .detach();
    }

    fn finish_upload_folder_scan(
        &mut self,
        node_id: String,
        directory: String,
        root: PathBuf,
        result: Result<Vec<LocalUploadFile>, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        if !self
            .file_browser
            .as_ref()
            .is_some_and(|browser| browser.node_id == node_id && browser.path == directory)
        {
            self.model.activity = "目录或节点已切换，本次文件夹上传已取消".to_owned();
            cx.notify();
            return;
        }
        match result {
            Ok(files) if files.is_empty() => {
                if let Some(browser) = self.file_browser.as_mut() {
                    browser.error = Some("所选文件夹没有可上传的文件".to_owned());
                    browser.status = None;
                }
                self.model.activity = "所选文件夹没有可上传的文件".to_owned();
                cx.notify();
            }
            Ok(files) => self.enqueue_upload_folder(root, files, cx),
            Err(error) => {
                let message = format!("无法读取上传文件夹 ({}): {error}", error.code());
                if let Some(browser) = self.file_browser.as_mut() {
                    browser.error = Some(message.clone());
                    browser.status = None;
                }
                self.model.activity = message;
                cx.notify();
            }
        }
    }

    pub(super) fn enqueue_upload_folder(
        &mut self,
        root: PathBuf,
        files: Vec<LocalUploadFile>,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        let Some(root_name) = root
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
        else {
            browser.error = Some("上传文件夹名称无效".to_owned());
            browser.status = None;
            cx.notify();
            return;
        };
        let base = browser.path.clone();
        let base_prefix = if base == "/" {
            "/".to_owned()
        } else {
            format!("{}/", base.trim_end_matches('/'))
        };
        let reserved = browser
            .uploads
            .iter()
            .filter(|task| !matches!(task.status, UploadTaskStatus::Cancelled))
            .filter_map(|task| task.remote_path.strip_prefix(&base_prefix))
            .map(|path| path.split('/').next().unwrap_or_default().to_owned())
            .collect::<Vec<_>>();
        let remote_root_name = unique_remote_name(&browser.entries, &reserved, &root_name);
        let relative_prefix = format!("{root_name}/");
        let mut added = 0_usize;
        for file in files {
            let relative = file
                .relative_path
                .strip_prefix(&relative_prefix)
                .unwrap_or(&file.relative_path);
            let remote_path = join_remote_path(&base, &format!("{remote_root_name}/{relative}"));
            let id = browser.next_upload_id;
            browser.next_upload_id += 1;
            browser.uploads.push(UploadTask {
                id,
                local_path: file.local_path,
                local_name: file.relative_path,
                remote_path,
                progress: Arc::new(Mutex::new(UploadProgress {
                    sent: 0,
                    total: Some(file.size),
                })),
                cancel: CancellationToken::new(),
                status: UploadTaskStatus::Queued,
            });
            added += 1;
        }
        if added == 0 {
            return;
        }
        browser.error = None;
        browser.status = Some(format!(
            "已加入上传队列 · 文件夹 {remote_root_name} · {added} 个文件"
        ));
        self.model.activity = browser.status.clone().unwrap_or_default();
        cx.notify();
        self.start_next_upload(cx);
    }

    pub(super) fn enqueue_uploads(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        let mut added = 0_usize;
        for local_path in paths {
            let Some(local_name) = local_path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
            else {
                continue;
            };
            let total = std::fs::metadata(&local_path)
                .ok()
                .map(|metadata| metadata.len());
            let reserved: Vec<String> = browser
                .uploads
                .iter()
                .filter(|task| !matches!(task.status, UploadTaskStatus::Cancelled))
                .map(|task| {
                    task.remote_path
                        .rsplit('/')
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                })
                .collect();
            let remote_name = unique_remote_name(&browser.entries, &reserved, &local_name);
            let remote_path = join_remote_path(&browser.path, &remote_name);
            let id = browser.next_upload_id;
            browser.next_upload_id += 1;
            browser.uploads.push(UploadTask {
                id,
                local_path,
                local_name,
                remote_path,
                progress: Arc::new(Mutex::new(UploadProgress { sent: 0, total })),
                cancel: CancellationToken::new(),
                status: UploadTaskStatus::Queued,
            });
            added += 1;
        }
        if added == 0 {
            return;
        }
        if let Some(browser) = self.file_browser.as_mut() {
            browser.error = None;
            browser.status = Some(format!("已加入上传队列 · {added} 个文件"));
        }
        cx.notify();
        self.start_next_upload(cx);
    }

    pub(super) fn start_next_upload(&mut self, cx: &mut Context<Self>) {
        if self
            .file_browser
            .as_ref()
            .is_some_and(|browser| browser.active_upload.is_some())
        {
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.loading {
            return;
        }
        let Some(index) = browser
            .uploads
            .iter()
            .position(|task| matches!(task.status, UploadTaskStatus::Queued))
        else {
            return;
        };
        let task_id = browser.uploads[index].id;
        let node_id = browser.node_id.clone();
        let directory = browser.path.clone();
        let local_path = browser.uploads[index].local_path.clone();
        let local_name = browser.uploads[index].local_name.clone();
        let remote_path = browser.uploads[index].remote_path.clone();
        let progress = Arc::clone(&browser.uploads[index].progress);
        let cancel = CancellationToken::new();
        {
            let task = &mut browser.uploads[index];
            task.cancel = cancel.clone();
            task.status = UploadTaskStatus::Uploading;
            if let Ok(mut state) = task.progress.lock() {
                state.sent = 0;
            }
        }
        browser.active_upload = Some(task_id);
        browser.status = Some(format!("正在上传 {local_name}…"));
        self.model.activity = format!("正在上传 {local_name} → {remote_path}");
        cx.notify();

        let worker_progress = Arc::clone(&progress);
        let task_node_id = node_id.clone();
        let task_local = local_path.clone();
        let task_remote = remote_path.clone();
        let worker = cx.background_executor().spawn(async move {
            runtime.upload_sftp_file_blocking(
                &task_node_id,
                &task_local,
                &task_remote,
                cancel,
                move |sent, total| {
                    if let Ok(mut state) = worker_progress.lock() {
                        state.sent = sent;
                        if total.is_some() {
                            state.total = total;
                        }
                    }
                },
            )
        });

        let done_node = node_id.clone();
        let done_local = local_name.clone();
        let done_dir = directory.clone();
        cx.spawn(async move |this, cx| {
            let result = worker.await;
            let _ = this.update(cx, |this, cx| {
                let mut refresh_directory = None;
                let has_more_queued;
                let outcome = {
                    let Some(browser) = this.file_browser.as_mut() else {
                        return;
                    };
                    if browser.node_id != done_node || browser.active_upload != Some(task_id) {
                        return;
                    }
                    browser.active_upload = None;
                    if let Some(task) = browser.uploads.iter_mut().find(|task| task.id == task_id) {
                        match result {
                            Ok(uploaded) => {
                                if let Ok(mut state) = task.progress.lock() {
                                    state.sent = uploaded.bytes;
                                }
                                task.status = UploadTaskStatus::Done {
                                    bytes: uploaded.bytes,
                                };
                            }
                            Err(error) if error.code() == "SSH_ABORTED" => {
                                task.status = UploadTaskStatus::Cancelled;
                            }
                            Err(error) => {
                                task.status = UploadTaskStatus::Failed(format!(
                                    "上传失败 ({}): {error}",
                                    error.code()
                                ));
                            }
                        }
                    }
                    let (completed, failed) = upload_queue_counts(browser);
                    has_more_queued = browser
                        .uploads
                        .iter()
                        .any(|task| matches!(task.status, UploadTaskStatus::Queued));
                    if completed > 0 && browser.path == done_dir {
                        refresh_directory = Some((done_node.clone(), done_dir.clone()));
                    }
                    if has_more_queued {
                        format!("已上传 {done_local} · 队列继续…")
                    } else {
                        format!("上传队列：{completed} 完成 · {failed} 失败")
                    }
                };
                this.model.activity = outcome.clone();
                if let Some((node_id, directory)) = refresh_directory {
                    this.load_files_directory(node_id, directory, cx);
                }
                if has_more_queued {
                    this.start_next_upload(cx);
                } else {
                    if let Some(browser) = this.file_browser.as_mut() {
                        browser.status = Some(outcome);
                    }
                    cx.notify();
                }
            });
        })
        .detach();

        let poll_node = node_id;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let Ok(active) = this.update(cx, |this, cx| {
                    let active = this.file_browser.as_ref().is_some_and(|browser| {
                        browser.node_id == poll_node && browser.active_upload == Some(task_id)
                    });
                    if active {
                        cx.notify();
                    }
                    active
                }) else {
                    break;
                };
                if !active {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn cancel_upload_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        let mut advance = false;
        {
            let Some(browser) = self.file_browser.as_mut() else {
                return;
            };
            let Some(task) = browser.uploads.iter_mut().find(|task| task.id == task_id) else {
                return;
            };
            match &task.status {
                UploadTaskStatus::Uploading => {
                    let name = task.local_name.clone();
                    task.cancel.cancel();
                    browser.status = Some(format!("正在取消上传 {name}…"));
                }
                UploadTaskStatus::Queued => {
                    task.status = UploadTaskStatus::Cancelled;
                    advance = true;
                }
                _ => return,
            }
        }
        if advance {
            self.start_next_upload(cx);
        }
        cx.notify();
    }

    pub(super) fn retry_upload_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        {
            let Some(browser) = self.file_browser.as_mut() else {
                return;
            };
            let Some(task) = browser.uploads.iter_mut().find(|task| task.id == task_id) else {
                return;
            };
            if !matches!(
                task.status,
                UploadTaskStatus::Failed(_) | UploadTaskStatus::Cancelled
            ) {
                return;
            }
            task.status = UploadTaskStatus::Queued;
            task.cancel = CancellationToken::new();
            if let Ok(mut state) = task.progress.lock() {
                state.sent = 0;
            }
            browser.status = Some(format!("已重新排队 {}", task.local_name));
        }
        cx.notify();
        self.start_next_upload(cx);
    }

    pub(super) fn dismiss_upload_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        browser.uploads.retain(|task| {
            task.id != task_id
                || matches!(
                    task.status,
                    UploadTaskStatus::Uploading | UploadTaskStatus::Queued
                )
        });
        if browser.uploads.is_empty() {
            browser.status = None;
        }
        cx.notify();
    }

    pub(super) fn open_new_folder_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || browser.file_action.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("文件夹名称"));
        input.update(cx, |state, cx| state.focus(window, cx));
        if let Some(browser) = self.file_browser.as_mut() {
            browser.file_action = Some(FileAction::NewFolder {
                input,
                error: None,
                busy: false,
            });
        }
        cx.notify();
    }

    pub(super) fn begin_rename_entry(
        &mut self,
        entry: SftpEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || browser.file_action.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("新名称"));
        input.update(cx, |state, cx| {
            state.set_value(entry.name.clone(), window, cx);
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        if let Some(browser) = self.file_browser.as_mut() {
            browser.file_action = Some(FileAction::Rename {
                entry,
                input,
                error: None,
                busy: false,
            });
        }
        cx.notify();
    }

    pub(super) fn begin_permissions_entry(
        &mut self,
        entry: SftpEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || browser.file_action.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("权限模式，例如 0644"));
        let initial = entry
            .permissions
            .map(|mode| format!("{:04o}", mode & 0o7777))
            .unwrap_or_else(|| {
                if entry.is_dir {
                    "0755".to_owned()
                } else {
                    "0644".to_owned()
                }
            });
        input.update(cx, |state, cx| {
            state.set_value(initial, window, cx);
            state.focus(window, cx);
        });
        if let Some(browser) = self.file_browser.as_mut() {
            browser.file_action = Some(FileAction::Permissions {
                entry,
                input,
                error: None,
                busy: false,
            });
        }
        cx.notify();
    }

    pub(super) fn request_delete_entry(&mut self, entry: SftpEntry, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || browser.file_action.is_some() {
            return;
        }
        if let Some(browser) = self.file_browser.as_mut() {
            browser.file_action = Some(FileAction::Delete {
                entry,
                error: None,
                busy: false,
            });
        }
        cx.notify();
    }

    pub(super) fn cancel_file_action(&mut self, cx: &mut Context<Self>) {
        if let Some(browser) = self.file_browser.as_mut() {
            browser.file_action = None;
        }
        cx.notify();
    }

    pub(super) fn set_file_action_error(&mut self, message: &str) {
        if let Some(action) = self
            .file_browser
            .as_mut()
            .and_then(|browser| browser.file_action.as_mut())
        {
            match action {
                FileAction::NewFolder { error, busy, .. }
                | FileAction::Rename { error, busy, .. }
                | FileAction::Permissions { error, busy, .. }
                | FileAction::Delete { error, busy, .. } => {
                    *busy = false;
                    *error = Some(message.to_owned());
                }
            }
        }
    }

    pub(super) fn confirm_file_action(&mut self, cx: &mut Context<Self>) {
        enum FileOp {
            CreateDir { target: String },
            Rename { old_path: String, target: String },
            Permissions { path: String, mode: u32 },
            Delete { path: String },
        }

        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading {
            return;
        }
        let node_id = browser.node_id.clone();
        let base_dir = browser.path.clone();
        let planned = match browser.file_action.as_ref() {
            None => return,
            Some(FileAction::NewFolder { input, busy, .. }) => {
                if *busy {
                    return;
                }
                let name = input.read(cx).value().trim().to_owned();
                match validate_entry_name(&name) {
                    Some(name) => Ok(FileOp::CreateDir {
                        target: join_remote_path(&base_dir, &name),
                    }),
                    None => Err("名称无效：不能为空，且不能包含 / 或 .."),
                }
            }
            Some(FileAction::Rename {
                entry, input, busy, ..
            }) => {
                if *busy {
                    return;
                }
                let name = input.read(cx).value().trim().to_owned();
                match validate_entry_name(&name) {
                    Some(name) if name == entry.name => Err("名称未变化"),
                    Some(name) => Ok(FileOp::Rename {
                        old_path: entry.path.clone(),
                        target: join_remote_path(&base_dir, &name),
                    }),
                    None => Err("名称无效：不能为空，且不能包含 / 或 .."),
                }
            }
            Some(FileAction::Permissions {
                entry, input, busy, ..
            }) => {
                if *busy {
                    return;
                }
                match parse_permission_mode(&input.read(cx).value()) {
                    Some(mode) => Ok(FileOp::Permissions {
                        path: entry.path.clone(),
                        mode,
                    }),
                    None => Err("权限模式无效：请输入 3-4 位八进制数，例如 0644"),
                }
            }
            Some(FileAction::Delete { entry, busy, .. }) => {
                if *busy {
                    return;
                }
                Ok(FileOp::Delete {
                    path: entry.path.clone(),
                })
            }
        };
        let op = match planned {
            Ok(op) => op,
            Err(message) => {
                self.set_file_action_error(message);
                cx.notify();
                return;
            }
        };
        match self
            .file_browser
            .as_mut()
            .and_then(|browser| browser.file_action.as_mut())
        {
            Some(FileAction::NewFolder { busy, error, .. })
            | Some(FileAction::Rename { busy, error, .. })
            | Some(FileAction::Permissions { busy, error, .. })
            | Some(FileAction::Delete { busy, error, .. }) => {
                *busy = true;
                *error = None;
            }
            None => return,
        }

        let (activity, task) = match op {
            FileOp::CreateDir { target } => {
                let task_node = node_id.clone();
                let task_target = target.clone();
                (
                    format!("正在创建文件夹 {target}…"),
                    cx.background_executor().spawn(async move {
                        runtime
                            .create_sftp_directory_blocking(&task_node, &task_target)
                            .map(|_| ())
                    }),
                )
            }
            FileOp::Rename { old_path, target } => {
                let task_node = node_id.clone();
                let task_target = target.clone();
                (
                    format!("正在重命名为 {target}…"),
                    cx.background_executor().spawn(async move {
                        runtime
                            .rename_sftp_entry_blocking(&task_node, &old_path, &task_target)
                            .map(|_| ())
                    }),
                )
            }
            FileOp::Permissions { path, mode } => {
                let task_node = node_id.clone();
                (
                    format!("正在将 {path} 的权限改为 {mode:04o}…"),
                    cx.background_executor().spawn(async move {
                        runtime.set_sftp_permissions_blocking(&task_node, &path, mode)
                    }),
                )
            }
            FileOp::Delete { path } => {
                let task_node = node_id.clone();
                (
                    format!("正在删除 {path}…"),
                    cx.background_executor().spawn(async move {
                        runtime.delete_sftp_entry_blocking(&task_node, &path)
                    }),
                )
            }
        };
        self.model.activity = activity;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_file_action(node_id, base_dir, result, cx);
            });
        })
        .detach();
    }

    pub(super) fn finish_file_action(
        &mut self,
        node_id: String,
        directory: String,
        result: Result<(), RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let mut done_message: Option<String> = None;
        {
            let Some(browser) = self.file_browser.as_mut() else {
                return;
            };
            if browser.node_id != node_id {
                return;
            }
            match result {
                Ok(()) => {
                    let label = match browser.file_action.as_ref() {
                        Some(FileAction::NewFolder { input, .. }) => {
                            format!("已创建文件夹 {}", input.read(cx).value().trim())
                        }
                        Some(FileAction::Rename { input, .. }) => {
                            format!("已重命名为 {}", input.read(cx).value().trim())
                        }
                        Some(FileAction::Permissions { input, .. }) => {
                            format!(
                                "已更新权限为 {}",
                                parse_permission_mode(&input.read(cx).value())
                                    .map(|mode| format!("{mode:04o}"))
                                    .unwrap_or_else(|| input.read(cx).value().trim().to_owned())
                            )
                        }
                        Some(FileAction::Delete { entry, .. }) => {
                            format!("已删除 {}", entry.name)
                        }
                        None => return,
                    };
                    browser.file_action = None;
                    browser.error = None;
                    browser.status = Some(label.clone());
                    done_message = Some(label);
                }
                Err(error) => {
                    let message = if error.code() == "SFTP_CONFLICT" {
                        format!("操作冲突：{error}")
                    } else {
                        format!("操作失败 ({}): {error}", error.code())
                    };
                    match browser.file_action.as_mut() {
                        Some(FileAction::NewFolder { error, busy, .. })
                        | Some(FileAction::Rename { error, busy, .. })
                        | Some(FileAction::Permissions { error, busy, .. })
                        | Some(FileAction::Delete { error, busy, .. }) => {
                            *busy = false;
                            *error = Some(message);
                        }
                        None => {}
                    }
                }
            }
        }
        if let Some(message) = done_message {
            self.model.activity = message;
            self.load_files_directory(node_id, directory, cx);
        }
        cx.notify();
    }

    pub(super) fn files_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.model.selected().cloned();
        let online = selected.as_ref().is_some_and(NodeSummary::is_online);
        let runtime_open = self.is_runtime_open();
        let browser = self.file_browser.as_ref().filter(|browser| {
            selected
                .as_ref()
                .is_some_and(|node| node.id == browser.node_id)
        });
        let editor = self.file_editor.as_ref().filter(|editor| {
            selected
                .as_ref()
                .is_some_and(|node| node.id == editor.node_id)
        });
        let hex_viewer = self.hex_viewer.as_ref().filter(|viewer| {
            selected
                .as_ref()
                .is_some_and(|node| node.id == viewer.node_id)
        });

        let locked = match selected.as_ref() {
            None => Some(gate_panel(
                "未选择节点",
                "请先在主机页选择一个节点后再浏览远程文件。",
                IconName::FolderOpen,
            )),
            Some(_) if !online => Some(gate_panel(
                "节点离线 · 文件工作台已锁定",
                "当前节点处于离线状态，无法建立 SFTP 会话。返回主机页可切换节点。",
                IconName::Lock,
            )),
            _ => None,
        };

        let is_locked = locked.is_some();
        let main = if let Some(panel) = locked {
            panel
        } else if !runtime_open {
            v_flex()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(0.))
                .h_full()
                .overflow_hidden()
                .child(files_pane_header(selected.as_ref(), "预览"))
                .child(
                    v_flex()
                        .flex_1()
                        .min_h(px(0.))
                        .p(px(20.))
                        .gap(px(12.))
                        .overflow_hidden()
                        .child(notice_banner(
                            theme::warning(),
                            IconName::Info,
                            "预览数据：连接真实工作区后，这里将通过 SFTP 加载远端目录，并支持上传、在线编辑文本文件与下载后用本机应用打开。",
                        ))
                        .child(self.files_workspace_hint(
                            selected.as_ref(),
                            browser.map(|browser| browser.path.as_str()),
                        )),
                )
                .into_any_element()
        } else if let Some(editor) = editor {
            self.file_editor_body(editor, cx)
        } else if let Some(viewer) = hex_viewer {
            self.hex_viewer_body(viewer, cx)
        } else if let Some(browser) = browser {
            v_flex()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(0.))
                .h_full()
                .overflow_hidden()
                .child(files_pane_header(selected.as_ref(), "编辑与预览"))
                .child(self.files_workspace_hint(selected.as_ref(), Some(browser.path.as_str())))
                .into_any_element()
        } else if let Some(node) = selected.as_ref() {
            self.files_ready_panel(node, cx)
        } else {
            gate_panel(
                "未选择节点",
                "请先在主机页选择一个节点后再浏览远程文件。",
                IconName::FolderOpen,
            )
        };

        let panel = if is_locked {
            None
        } else if !runtime_open {
            Some(files_preview_panel())
        } else {
            browser.map(|browser| self.files_browser_body(browser, cx))
        };
        let has_panel = panel.is_some();

        h_flex()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .h_full()
            .overflow_hidden()
            .bg(theme::canvas())
            .when_some(panel, |this, panel| {
                this.child(
                    v_flex()
                        .w(px(344.))
                        .h_full()
                        .flex_shrink_0()
                        .min_h(px(0.))
                        .overflow_hidden()
                        .border_r_1()
                        .border_color(theme::hairline_soft())
                        .child(panel),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .h_full()
                    .overflow_hidden()
                    .when(!has_panel, |this| this.p(px(20.)))
                    .child(main),
            )
            .child(self.session_rail(cx))
            .into_any_element()
    }

    pub(super) fn files_workspace_hint(
        &self,
        node: Option<&NodeSummary>,
        browser_path: Option<&str>,
    ) -> AnyElement {
        let mono = "monospace";
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .bg(theme::canvas())
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(icon_tile(IconName::FileText, theme::text_faint(), 46.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_semibold()
                    .text_color(theme::text_body())
                    .child("选择一个文件进行编辑或预览"),
            )
            .child(
                div()
                    .max_w(px(520.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(theme::text_faint())
                    .child(format!(
                        "{} · 点击左侧文本文件在线编辑，二进制文件可切换十六进制预览。",
                        node.map(|node| node.name.as_str()).unwrap_or("远程主机")
                    )),
            )
            .when_some(browser_path, |this, path| {
                this.child(
                    div()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(6.))
                        .bg(theme::surface())
                        .font_family(mono)
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child(if path.is_empty() {
                            "/".to_owned()
                        } else {
                            path.to_owned()
                        }),
                )
            })
            .into_any_element()
    }

    pub(super) fn files_ready_panel(
        &self,
        node: &NodeSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(icon_tile(IconName::FolderOpen, theme::warning(), 48.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child(format!("浏览 {} 的文件", node.name)),
            )
            .child(
                div()
                    .max_w(px(430.))
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(theme::text_muted())
                    .child("通过 SFTP 加载远端目录；可上传本地文件，点击文本文件在内置编辑器打开，其他文件下载后交给系统默认应用打开。"),
            )
            .child(
                Button::new("start-files-browser")
                    .primary()
                    .h(px(34.))
                    .px(px(14.))
                    .rounded(px(8.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_files_for_selected(cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::FolderOpen, 14., theme::primary_ink()))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_semibold()
                                    .text_color(theme::primary_ink())
                                    .child("打开文件工作台"),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn file_editor_body(
        &self,
        editor: &FileEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = editor.input.read(cx).value().to_string();
        let dirty = current != editor.original;
        let mono = cx.theme().mono_font_family.clone();
        let can_save = dirty && !editor.loading && !editor.saving && editor.revision.is_some();

        let header = h_flex()
            .h(px(38.))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(theme::icon(IconName::FileText, 14., theme::accent()))
            .child(
                div()
                    .text_size(px(12.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child(editor.name.clone()),
            )
            .when(dirty, |this| {
                this.child(
                    div()
                        .id("editor-dirty")
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme::warning().opacity(0.14))
                        .text_size(px(9.))
                        .font_medium()
                        .text_color(theme::warning())
                        .child("未保存")
                        .test_support(),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_family(mono.clone())
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child(editor.path.clone()),
            )
            .when(
                !editor.loading && !editor.saving && editor.conflict,
                |this| {
                    this.child(
                        Button::new("editor-reload")
                            .outline()
                            .h(px(26.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_file_editor(window, cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(theme::text_body())
                                    .child("重新加载"),
                            ),
                    )
                },
            )
            .child(
                Button::new("editor-save-as")
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .disabled(
                        editor.loading
                            || editor.saving
                            || editor.save_as.is_some()
                            || editor.revision.is_none(),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_editor_save_as(window, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .child("另存为"),
                    ),
            )
            .child(
                Button::new("editor-find-replace")
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .disabled(editor.loading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(editor) = this.file_editor.as_ref() {
                            let input = editor.input.clone();
                            input.update(cx, |state, cx| state.open_search(true, cx));
                        }
                    }))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .child("查找替换"),
                    ),
            )
            .child(
                Button::new("editor-save")
                    .outline()
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .disabled(!can_save)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.save_file_editor(window, cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(theme::icon(IconName::Save, 12., theme::text_body()))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(theme::text_body())
                                    .child(if editor.saving {
                                        "保存中…"
                                    } else {
                                        "保存"
                                    }),
                            ),
                    ),
            )
            .child(
                Button::new("editor-close")
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .on_click(cx.listener(|this, _, _, cx| this.request_close_file_editor(cx)))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(theme::icon(IconName::X, 12., theme::text_muted()))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_body())
                                    .child("关闭"),
                            ),
                    ),
            );

        let body = if editor.loading {
            gate_panel(
                "正在打开文本文件…",
                "通过 SFTP 读取远端文件内容（最大 1 MiB，支持 UTF-8 / UTF-16 / GBK 文本）。",
                IconName::FileText,
            )
        } else if let Some(error) = &editor.error
            && editor.revision.is_none()
        {
            v_flex()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .rounded(px(10.))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::surface())
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(icon_tile(IconName::CircleAlert, theme::danger(), 44.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child("无法打开文本文件"),
                )
                .child(
                    div()
                        .max_w(px(460.))
                        .text_center()
                        .text_size(px(10.5))
                        .text_color(theme::danger())
                        .child(error.clone()),
                )
                .child(
                    Button::new("editor-retry")
                        .outline()
                        .h(px(30.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reload_file_editor(window, cx);
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(theme::icon(IconName::RefreshCw, 12., theme::text_body()))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_medium()
                                        .text_color(theme::text_body())
                                        .child("重试"),
                                ),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .id("file-editor")
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .p(px(10.))
                .child(
                    Editor::new(&editor.input)
                        .appearance(false)
                        .bordered(false)
                        .h(relative(1.)),
                )
                .test_support()
                .into_any_element()
        };

        let status_line = if editor.saving {
            "正在保存…".to_owned()
        } else if dirty {
            "有未保存的修改".to_owned()
        } else {
            editor.status.clone().unwrap_or_default()
        };

        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .rounded(px(10.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .overflow_hidden()
            .child(header)
            .when_some(editor.save_as.as_ref(), |this, save_as| {
                this.child(
                    v_flex()
                        .w_full()
                        .flex_shrink_0()
                        .gap(px(6.))
                        .px(px(10.))
                        .py(px(8.))
                        .bg(theme::surface_raised())
                        .border_b_1()
                        .border_color(theme::hairline_soft())
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.))
                                        .font_medium()
                                        .text_color(theme::text_muted())
                                        .child("另存为"),
                                )
                                .child(
                                    Input::new(&save_as.input)
                                        .id("editor-save-as-input")
                                        .w_full(),
                                )
                                .child(
                                    Button::new("editor-save-as-confirm")
                                        .outline()
                                        .h(px(26.))
                                        .px(px(9.))
                                        .rounded(px(6.))
                                        .disabled(save_as.saving)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_editor_save_as(window, cx);
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_medium()
                                                .text_color(theme::text_body())
                                                .child(if save_as.saving {
                                                    "保存中…"
                                                } else {
                                                    "保存"
                                                }),
                                        ),
                                )
                                .child(
                                    Button::new("editor-save-as-cancel")
                                        .ghost()
                                        .h(px(26.))
                                        .px(px(8.))
                                        .rounded(px(6.))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel_editor_save_as(window, cx);
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(theme::text_body())
                                                .child("取消"),
                                        ),
                                ),
                        )
                        .when_some(save_as.error.clone(), |this, error| {
                            this.child(
                                div()
                                    .id("editor-save-as-error")
                                    .w_full()
                                    .text_size(px(10.))
                                    .text_color(theme::danger())
                                    .child(error)
                                    .test_support(),
                            )
                        }),
                )
            })
            .child(body)
            .when(
                !editor.loading && editor.revision.is_some() && editor.error.is_some(),
                |this| {
                    this.child(
                        div()
                            .id("editor-error")
                            .w_full()
                            .flex_shrink_0()
                            .border_t_1()
                            .border_color(theme::danger().opacity(0.22))
                            .p(px(7.))
                            .child(notice_banner(
                                theme::danger(),
                                IconName::CircleAlert,
                                editor.error.clone().unwrap_or_default(),
                            ))
                            .test_support(),
                    )
                },
            )
            .when(editor.confirm_close, |this| {
                this.child(
                    h_flex()
                        .id("editor-close-confirm")
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .bg(theme::warning().opacity(0.08))
                        .border_t_1()
                        .border_color(theme::warning().opacity(0.22))
                        .child(theme::icon(IconName::CircleAlert, 12., theme::warning()))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(10.5))
                                .text_color(theme::warning())
                                .child("有未保存的修改，关闭将丢弃这些修改。"),
                        )
                        .child(
                            Button::new("editor-keep-editing")
                                .ghost()
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_close_file_editor(cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme::text_body())
                                        .child("继续编辑"),
                                ),
                        )
                        .child(
                            Button::new("editor-discard")
                                .outline()
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.discard_file_editor(cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .font_medium()
                                        .text_color(theme::text_body())
                                        .child("放弃修改并关闭"),
                                ),
                        )
                        .test_support(),
                )
            })
            .child(
                h_flex()
                    .h(px(28.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(8.))
                    .items_center()
                    .border_t_1()
                    .border_color(theme::hairline_soft())
                    .bg(theme::sidebar())
                    .child(theme::icon(IconName::FileText, 11., theme::text_faint()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(if editor.error.is_some() {
                                theme::danger()
                            } else {
                                theme::text_faint()
                            })
                            .child(status_line),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(format!(
                                "{} · {}",
                                editor.encoding.label(),
                                editor.line_ending.label()
                            )),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn hex_viewer_body(&self, viewer: &HexViewer, cx: &mut Context<Self>) -> AnyElement {
        let detail = viewer
            .preview
            .as_ref()
            .map(|preview| {
                format!(
                    "{} · {}",
                    format_size(preview.total_size),
                    if preview.truncated {
                        format!("显示前 {} 字节", preview.bytes.len())
                    } else {
                        format!("{} 字节", preview.bytes.len())
                    }
                )
            })
            .unwrap_or_else(|| "只读十六进制预览".to_owned());
        let header = h_flex()
            .h(px(38.))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(theme::icon(IconName::FileText, 14., theme::accent()))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child(viewer.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child(viewer.path.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child(detail),
            )
            .child(
                Button::new("hex-download")
                    .outline()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .on_click(cx.listener(|this, _, _, cx| this.download_hex_viewer_file(cx)))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child("下载并打开"),
                    ),
            )
            .child(
                Button::new("hex-close")
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .on_click(cx.listener(|this, _, _, cx| this.close_hex_viewer(cx)))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .child("关闭"),
                    ),
            );

        let body = if viewer.loading {
            gate_panel(
                "正在读取十六进制预览…",
                "只读取文件开头 4 KiB，不修改远端文件。",
                IconName::FileText,
            )
        } else if let Some(error) = &viewer.error {
            v_flex()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(icon_tile(IconName::CircleAlert, theme::danger(), 42.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child("无法读取十六进制预览"),
                )
                .child(
                    div()
                        .max_w(px(460.))
                        .text_center()
                        .text_size(px(10.5))
                        .text_color(theme::danger())
                        .child(error.clone()),
                )
                .child(
                    Button::new("hex-retry")
                        .outline()
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .on_click(cx.listener(|this, _, _, cx| this.retry_hex_viewer(cx)))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme::text_body())
                                .child("重试"),
                        ),
                )
                .into_any_element()
        } else if let Some(preview) = &viewer.preview {
            let mono = cx.theme().mono_font_family.clone();
            if preview.bytes.is_empty() {
                gate_panel("文件为空", "没有可显示的字节。", IconName::FileText)
            } else {
                let rows = preview
                    .bytes
                    .chunks(16)
                    .enumerate()
                    .map(|(row, chunk)| {
                        let offset = row * 16;
                        let hex = chunk
                            .iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        let ascii = chunk
                            .iter()
                            .map(|byte| {
                                if byte.is_ascii_graphic() || *byte == b' ' {
                                    *byte as char
                                } else {
                                    '.'
                                }
                            })
                            .collect::<String>();
                        h_flex()
                            .w_full()
                            .h(px(18.))
                            .flex_shrink_0()
                            .gap(px(14.))
                            .font_family(mono.clone())
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child(
                                div()
                                    .w(px(72.))
                                    .flex_shrink_0()
                                    .text_color(theme::accent())
                                    .child(format!("{offset:08x}")),
                            )
                            .child(div().w(px(380.)).flex_shrink_0().child(hex))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .whitespace_nowrap()
                                    .child(ascii),
                            )
                            .into_any_element()
                    })
                    .collect::<Vec<_>>();
                v_flex()
                    .id("hex-dump")
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(12.))
                    .py(px(8.))
                    .children(rows)
                    .test_support()
                    .into_any_element()
            }
        } else {
            gate_panel("没有预览数据", "请重新加载文件。", IconName::FileText)
        };

        v_flex()
            .id("hex-viewer")
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .rounded(px(10.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .overflow_hidden()
            .child(header)
            .child(body)
            .test_support()
            .into_any_element()
    }

    pub(super) fn upload_queue_panel(
        &self,
        browser: &FileBrowser,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let uploading = browser
            .uploads
            .iter()
            .filter(|task| matches!(task.status, UploadTaskStatus::Uploading))
            .count();
        let queued = browser
            .uploads
            .iter()
            .filter(|task| matches!(task.status, UploadTaskStatus::Queued))
            .count();
        let (completed, failed) = upload_queue_counts(browser);
        let cancelled = browser
            .uploads
            .iter()
            .filter(|task| matches!(task.status, UploadTaskStatus::Cancelled))
            .count();
        let mut summary = format!(
            "传输队列 · {uploading} 上传中 · {queued} 排队 · {completed} 完成 · {failed} 失败"
        );
        if cancelled > 0 {
            summary.push_str(&format!(" · {cancelled} 已取消"));
        }

        let active_ratio = browser
            .active_upload
            .and_then(|id| browser.uploads.iter().find(|task| task.id == id))
            .and_then(|task| {
                let (sent, total) = task
                    .progress
                    .lock()
                    .map(|progress| (progress.sent, progress.total))
                    .unwrap_or((0, None));
                let total = total?;
                (total > 0).then(|| (sent as f64 / total as f64).clamp(0., 1.) as f32)
            });

        let rows = browser
            .uploads
            .iter()
            .rev()
            .map(|task| {
                let (icon, tone, label) = match &task.status {
                    UploadTaskStatus::Queued => (
                        IconName::Clock,
                        theme::text_faint(),
                        format!("排队中 · {}", task.local_name),
                    ),
                    UploadTaskStatus::Uploading => {
                        let (sent, total) = task
                            .progress
                            .lock()
                            .map(|progress| (progress.sent, progress.total))
                            .unwrap_or((0, None));
                        let percent = total.and_then(|total| {
                            (total > 0).then(|| {
                                ((sent as f64 / total as f64) * 100.).clamp(0., 100.) as f32
                            })
                        });
                        (
                            IconName::Upload,
                            theme::accent(),
                            upload_status_label(&task.local_name, sent, total, percent),
                        )
                    }
                    UploadTaskStatus::Done { bytes } => (
                        IconName::CircleCheck,
                        theme::success(),
                        format!("已上传 {} · {}", task.local_name, format_size(*bytes)),
                    ),
                    UploadTaskStatus::Failed(message) => (
                        IconName::CircleAlert,
                        theme::danger(),
                        format!("{} · {message}", task.local_name),
                    ),
                    UploadTaskStatus::Cancelled => (
                        IconName::CircleX,
                        theme::text_faint(),
                        format!("已取消 {}", task.local_name),
                    ),
                };
                let task_id = task.id;
                let is_active = matches!(
                    task.status,
                    UploadTaskStatus::Uploading | UploadTaskStatus::Queued
                );
                let can_retry = matches!(
                    task.status,
                    UploadTaskStatus::Failed(_) | UploadTaskStatus::Cancelled
                );
                let cancel_label = if matches!(task.status, UploadTaskStatus::Queued) {
                    "移除"
                } else {
                    "取消"
                };
                h_flex()
                    .id(format!("upload-task-{task_id}"))
                    .w_full()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(7.))
                    .items_center()
                    .child(theme::icon(icon, 12., tone))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(tone)
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(110.))
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child(task.remote_path.clone()),
                    )
                    .when(is_active, |this| {
                        this.child(
                            Button::new(format!("upload-cancel-{task_id}"))
                                .ghost()
                                .h(px(20.))
                                .px(px(6.))
                                .rounded(px(4.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cancel_upload_task(task_id, cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_body())
                                        .child(cancel_label),
                                ),
                        )
                    })
                    .when(can_retry, |this| {
                        this.child(
                            Button::new(format!("upload-retry-{task_id}"))
                                .outline()
                                .h(px(20.))
                                .px(px(6.))
                                .rounded(px(4.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.retry_upload_task(task_id, cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .font_medium()
                                        .text_color(theme::text_body())
                                        .child("重试"),
                                ),
                        )
                    })
                    .when(!is_active, |this| {
                        this.child(
                            Button::new(format!("upload-dismiss-{task_id}"))
                                .ghost()
                                .h(px(20.))
                                .px(px(6.))
                                .rounded(px(4.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dismiss_upload_task(task_id, cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_faint())
                                        .child("移除"),
                                ),
                        )
                    })
                    .test_support()
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        v_flex()
            .id("upload-queue")
            .w_full()
            .flex_shrink_0()
            .bg(theme::sidebar())
            .border_t_1()
            .border_color(theme::hairline_soft())
            .test_support()
            .when_some(active_ratio, |this, ratio| {
                this.child(
                    div()
                        .w_full()
                        .h(px(3.))
                        .bg(theme::surface_inset())
                        .child(div().h_full().w(relative(ratio)).bg(theme::accent())),
                )
            })
            .child(
                h_flex()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .items_center()
                    .gap(px(6.))
                    .child(theme::icon(IconName::Upload, 11., theme::text_muted()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child(summary),
                    ),
            )
            .child(
                v_flex()
                    .id("upload-queue-list")
                    .w_full()
                    .max_h(px(132.))
                    .overflow_y_scroll()
                    .py(px(2.))
                    .children(rows)
                    .test_support(),
            )
            .into_any_element()
    }

    pub(super) fn file_action_bar(
        &self,
        action: &FileAction,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (icon, tone, title, confirm_id, cancel_id, confirm_label) = match action {
            FileAction::NewFolder { .. } => (
                IconName::FolderPlus,
                theme::text_muted(),
                "新建文件夹".to_owned(),
                "file-new-folder-confirm",
                "file-new-folder-cancel",
                "创建",
            ),
            FileAction::Rename { entry, .. } => (
                IconName::Pencil,
                theme::text_muted(),
                format!("重命名 {}", entry.name),
                "file-rename-confirm",
                "file-rename-cancel",
                "重命名",
            ),
            FileAction::Permissions { entry, .. } => (
                IconName::ShieldCheck,
                theme::text_muted(),
                format!("修改 {} 的权限", entry.name),
                "file-permissions-confirm",
                "file-permissions-cancel",
                "应用",
            ),
            FileAction::Delete { entry, .. } => (
                IconName::Trash,
                theme::danger(),
                format!(
                    "删除{} {}？{}",
                    if entry.is_dir { "文件夹" } else { "文件" },
                    entry.name,
                    if entry.is_dir {
                        "（仅支持空文件夹）"
                    } else {
                        ""
                    }
                ),
                "file-delete-confirm",
                "file-delete-cancel",
                "删除",
            ),
        };
        let is_delete = matches!(action, FileAction::Delete { .. });
        let (busy, error) = match action {
            FileAction::NewFolder { busy, error, .. }
            | FileAction::Rename { busy, error, .. }
            | FileAction::Permissions { busy, error, .. }
            | FileAction::Delete { busy, error, .. } => (*busy, error.clone()),
        };
        let mut row = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .child(theme::icon(icon, 12., tone))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .font_medium()
                    .text_color(if is_delete {
                        theme::text_strong()
                    } else {
                        theme::text_muted()
                    })
                    .child(title),
            );
        match action {
            FileAction::NewFolder { input, .. } => {
                row = row.child(Input::new(input).id("file-new-folder-input").w_full());
            }
            FileAction::Rename { input, .. } => {
                row = row.child(Input::new(input).id("file-rename-input").w_full());
            }
            FileAction::Permissions { input, .. } => {
                row = row.child(Input::new(input).id("file-permissions-input").w_full());
            }
            FileAction::Delete { .. } => {
                row = row.child(div().flex_1());
            }
        }
        row = row
            .child(
                Button::new(confirm_id)
                    .when(is_delete, |this| this.danger())
                    .when(!is_delete, |this| this.outline())
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_file_action(cx)))
                    .label(confirm_label),
            )
            .child(
                Button::new(cancel_id)
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_file_action(cx)))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .child("取消"),
                    ),
            );
        v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(6.))
            .px(px(10.))
            .py(px(8.))
            .bg(theme::surface_raised())
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(row)
            .when_some(error, |this, error| {
                this.child(
                    div()
                        .id("file-action-error")
                        .w_full()
                        .text_size(px(10.))
                        .text_color(theme::danger())
                        .child(error)
                        .test_support(),
                )
            })
            .into_any_element()
    }

    pub(super) fn file_navigation_bar(
        &self,
        browser: &FileBrowser,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bookmarked = browser.bookmarks.iter().any(|path| path == &browser.path);
        let can_up = browser.parent.is_some();
        let path = if browser.path.is_empty() {
            "/".to_owned()
        } else {
            browser.path.clone()
        };
        let bookmarks = browser
            .bookmarks
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>();
        let recent = browser
            .recent_directories
            .iter()
            .filter(|path| *path != &browser.path && !browser.bookmarks.contains(path))
            .take(3)
            .cloned()
            .collect::<Vec<_>>();
        let has_chips = !bookmarks.is_empty() || !recent.is_empty();

        let crumb = h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .px(px(8.))
            .gap(px(2.))
            .items_center()
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(
                files_icon_button("file-up", IconName::ArrowUp, can_up)
                    .when(can_up, |this| {
                        this.on_click(cx.listener(|this, _, _, cx| this.go_up_files(cx)))
                    })
                    .test_support(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .px(px(8.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.5))
                    .text_color(theme::text_body())
                    .child(path),
            )
            .child(
                files_icon_button(
                    "files-bookmark-toggle",
                    if bookmarked {
                        IconName::StarOff
                    } else {
                        IconName::Star
                    },
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_current_directory_bookmark(cx)))
                .test_support(),
            );

        v_flex()
            .flex_shrink_0()
            .child(crumb)
            .when(has_chips, move |this| {
                this.child(
                    h_flex()
                        .h(px(32.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .gap(px(4.))
                        .items_center()
                        .overflow_hidden()
                        .border_b_1()
                        .border_color(theme::hairline_soft())
                        .when(!bookmarks.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child("收藏"),
                            )
                            .children(
                                bookmarks.into_iter().enumerate().map(|(index, path)| {
                                    let target = path.clone();
                                    div()
                                        .id(format!("file-bookmark-{index}"))
                                        .h(px(22.))
                                        .max_w(px(96.))
                                        .px(px(7.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(5.))
                                        .bg(theme::surface())
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::surface_raised()))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_bookmarked_directory(target.clone(), cx);
                                        }))
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(10.5))
                                                .text_color(theme::text_body())
                                                .child(path),
                                        )
                                        .test_support()
                                }),
                            )
                        })
                        .when(!recent.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child("最近"),
                            )
                            .children(
                                recent.into_iter().enumerate().map(|(index, path)| {
                                    let target = path.clone();
                                    div()
                                        .id(format!("file-recent-{index}"))
                                        .h(px(22.))
                                        .max_w(px(96.))
                                        .px(px(7.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(5.))
                                        .bg(theme::surface())
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::surface_raised()))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_bookmarked_directory(target.clone(), cx);
                                        }))
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(10.5))
                                                .text_color(theme::text_faint())
                                                .child(path),
                                        )
                                        .test_support()
                                }),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    pub(super) fn files_browser_body(
        &self,
        browser: &FileBrowser,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if browser.loading && browser.entries.is_empty() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(icon_tile(IconName::FolderOpen, theme::text_faint(), 42.))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(theme::text_muted())
                        .child("正在读取目录…"),
                )
                .into_any_element();
        }
        if let Some(error) = &browser.error
            && browser.entries.is_empty()
        {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .p(px(16.))
                .child(icon_tile(IconName::CircleAlert, theme::danger(), 44.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child("无法读取远端目录"),
                )
                .child(
                    div()
                        .max_w(px(300.))
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(theme::danger())
                        .child(error.clone()),
                )
                .child(
                    Button::new("files-retry")
                        .outline()
                        .h(px(30.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .on_click(cx.listener(|this, _, _, cx| this.refresh_files(cx)))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(theme::icon(IconName::RefreshCw, 12., theme::text_body()))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_medium()
                                        .text_color(theme::text_body())
                                        .child("重试"),
                                ),
                        ),
                )
                .into_any_element();
        }

        let status_text = if let Some(error) = &browser.error {
            error.clone()
        } else if let Some(status) = &browser.status {
            status.clone()
        } else if browser.loading {
            "正在刷新目录…".to_owned()
        } else {
            "点击文本文件编辑 · 可复制/剪切后进入目标目录粘贴 · 其他文件下载打开".to_owned()
        };
        let mono = cx.theme().mono_font_family.clone();
        let loading = browser.loading;
        let can_upload = !loading;
        let can_new_folder = !loading && browser.file_action.is_none();
        let sort_label = browser.sort.label();

        v_flex()
            .size_full()
            .min_h(px(0.))
            .bg(theme::canvas())
            .overflow_hidden()
            .child(
                h_flex()
                    .h(px(40.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(2.))
                    .items_center()
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("文件"),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("files-upload")
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("上传本地文件")
                            .disabled(!can_upload)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_upload_file(cx);
                            }))
                            .child(theme::icon(
                                IconName::Upload,
                                15.,
                                if can_upload {
                                    theme::text_muted()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .child(
                        Button::new("files-upload-folder")
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("上传文件夹（递归）")
                            .disabled(!can_upload)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_upload_folder(cx);
                            }))
                            .child(theme::icon(
                                IconName::FolderUp,
                                15.,
                                if can_upload {
                                    theme::text_muted()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .child(
                        Button::new("files-new-folder")
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("新建文件夹")
                            .disabled(!can_new_folder)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_folder_input(window, cx);
                            }))
                            .child(theme::icon(
                                IconName::FolderPlus,
                                15.,
                                if can_new_folder {
                                    theme::text_muted()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .child(
                        Button::new("files-refresh")
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("刷新目录")
                            .disabled(loading)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_files(cx)))
                            .child(theme::icon(
                                IconName::RefreshCw,
                                15.,
                                if loading {
                                    theme::text_faint()
                                } else {
                                    theme::text_muted()
                                },
                            )),
                    )
                    .child(
                        Button::new("files-sort")
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("切换排序（目录优先）")
                            .on_click(cx.listener(|this, _, _, cx| this.cycle_file_sort(cx)))
                            .child(theme::icon(IconName::ArrowUpDown, 15., theme::text_muted())),
                    )
                    .child(
                        div()
                            .px(px(4.))
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child(sort_label.to_owned()),
                    ),
            )
            .child(self.file_navigation_bar(browser, cx))
            .when_some(browser.file_action.as_ref(), |this, action| {
                this.child(self.file_action_bar(action, cx))
            })
            .when_some(browser.clipboard.as_ref(), |this, clipboard| {
                this.child(self.file_clipboard_bar(clipboard, browser, cx))
            })
            .child(
                h_flex()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child("名称"),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .text_right()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child("大小"),
                    )
                    .child(
                        div()
                            .w(px(88.))
                            .text_right()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child("修改时间"),
                    ),
            )
            .child(
                v_flex()
                    .id("file-list")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .when(browser.entries.is_empty(), |this| {
                        this.child(
                            v_flex()
                                .w_full()
                                .py(px(48.))
                                .items_center()
                                .gap(px(6.))
                                .child(theme::icon(IconName::FolderOpen, 20., theme::text_faint()))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(theme::text_muted())
                                        .child("这个目录是空的"),
                                ),
                        )
                    })
                    .children(
                        browser
                            .entries
                            .iter()
                            .map(|entry| self.file_row(entry, browser.busy.as_deref(), &mono, cx)),
                    )
                    .test_support(),
            )
            .when(!browser.uploads.is_empty(), |this| {
                this.child(self.upload_queue_panel(browser, cx))
            })
            .child(
                h_flex()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(8.))
                    .items_center()
                    .border_t_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child(format!("{} 项", browser.entries.len())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_right()
                            .text_size(px(10.5))
                            .text_color(if browser.error.is_some() {
                                theme::danger()
                            } else {
                                theme::text_faint()
                            })
                            .child(status_text),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn file_clipboard_bar(
        &self,
        clipboard: &FileClipboard,
        browser: &FileBrowser,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (action, tone) = match clipboard.mode {
            FileClipboardMode::Copy => ("复制", theme::accent()),
            FileClipboardMode::Cut => ("剪切", theme::warning()),
        };
        let blocked = clipboard.busy || browser.loading || browser.file_action.is_some();
        h_flex()
            .h(px(34.))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface_raised())
            .child(
                div()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(tone.opacity(0.14))
                    .text_size(px(9.))
                    .font_medium()
                    .text_color(tone)
                    .child(action),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(10.5))
                    .text_color(theme::text_body())
                    .child(clipboard.source.name.clone()),
            )
            .child(
                Button::new("file-paste")
                    .outline()
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(5.))
                    .disabled(blocked)
                    .on_click(cx.listener(|this, _, _, cx| this.paste_file_clipboard(cx)))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child(if clipboard.busy {
                                "处理中…"
                            } else {
                                "粘贴到当前目录"
                            }),
                    ),
            )
            .child(
                Button::new("file-clipboard-clear")
                    .ghost()
                    .h(px(24.))
                    .px(px(6.))
                    .rounded(px(5.))
                    .disabled(blocked)
                    .on_click(cx.listener(|this, _, _, cx| this.clear_file_clipboard(cx)))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child("清除"),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn file_row(
        &self,
        entry: &SftpEntry,
        busy: Option<&str>,
        mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_busy = busy.is_some_and(|name| name == entry.name);
        let icon = if entry.is_dir {
            IconName::Folder
        } else {
            file_icon(&entry.name)
        };
        let color = if entry.is_dir {
            theme::warning()
        } else {
            file_kind_color(&entry.name)
        };
        let group = format!("file-row-{}", entry.name);
        div()
            .id(format!("file-entry-{}", entry.name))
            .group(group.clone())
            .relative()
            .w_full()
            .h(px(32.))
            .flex_shrink_0()
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(9.))
            .cursor_pointer()
            .hover(|style| style.bg(theme::surface_raised()))
            .on_click(cx.listener({
                let entry = entry.clone();
                move |this, _, window, cx| this.handle_file_entry(entry.clone(), window, cx)
            }))
            .child(theme::icon(icon, 16., color))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.5))
                    .text_color(if entry.is_dir {
                        theme::text_body()
                    } else {
                        theme::text_strong()
                    })
                    .child(entry.name.clone()),
            )
            .when(entry.is_symlink, |this| {
                this.child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme::surface_raised())
                        .text_size(px(9.5))
                        .text_color(theme::text_faint())
                        .child("link"),
                )
            })
            .when(is_busy, |this| {
                this.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::text_muted())
                        .child("下载中…"),
                )
            })
            .child(
                div()
                    .w(px(60.))
                    .flex_shrink_0()
                    .text_right()
                    .font_family(mono.clone())
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child(if entry.is_dir {
                        "—".to_owned()
                    } else {
                        format_size(entry.size)
                    }),
            )
            .child(
                div()
                    .w(px(88.))
                    .flex_shrink_0()
                    .text_right()
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child(format_time_ms(entry.modified_ms)),
            )
            .child(
                h_flex()
                    .absolute()
                    .right(px(6.))
                    .top(px(4.))
                    .h(px(24.))
                    .items_center()
                    .gap(px(1.))
                    .px(px(3.))
                    .rounded(px(6.))
                    .bg(theme::surface_raised())
                    .opacity(0.)
                    .group_hover(group, |style| style.opacity(1.))
                    .when(entry.is_dir, |this| {
                        this.child(
                            Button::new(format!("file-download-dir-{}", entry.name))
                                .ghost()
                                .h(px(22.))
                                .px(px(5.))
                                .rounded(px(4.))
                                .on_click(cx.listener({
                                    let entry = entry.clone();
                                    move |this, _, _, cx| {
                                        this.pick_download_directory(entry.clone(), cx);
                                        cx.stop_propagation();
                                    }
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme::text_body())
                                        .child("下载"),
                                ),
                        )
                    })
                    .child(
                        Button::new(format!("file-copy-{}", entry.name))
                            .ghost()
                            .h(px(22.))
                            .px(px(5.))
                            .rounded(px(4.))
                            .on_click(cx.listener({
                                let entry = entry.clone();
                                move |this, _, _, cx| {
                                    this.copy_file_entry(entry.clone(), cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child("复制"),
                            ),
                    )
                    .child(
                        Button::new(format!("file-cut-{}", entry.name))
                            .ghost()
                            .h(px(22.))
                            .px(px(5.))
                            .rounded(px(4.))
                            .on_click(cx.listener({
                                let entry = entry.clone();
                                move |this, _, _, cx| {
                                    this.cut_file_entry(entry.clone(), cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child("剪切"),
                            ),
                    )
                    .child(
                        Button::new(format!("file-permissions-{}", entry.name))
                            .ghost()
                            .h(px(22.))
                            .px(px(5.))
                            .rounded(px(4.))
                            .on_click(cx.listener({
                                let entry = entry.clone();
                                move |this, _, window, cx| {
                                    this.begin_permissions_entry(entry.clone(), window, cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child("权限"),
                            ),
                    )
                    .child(
                        Button::new(format!("file-rename-{}", entry.name))
                            .ghost()
                            .size(px(22.))
                            .rounded(px(4.))
                            .on_click(cx.listener({
                                let entry = entry.clone();
                                move |this, _, window, cx| {
                                    this.begin_rename_entry(entry.clone(), window, cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .child(theme::icon(IconName::Pencil, 12., theme::text_muted())),
                    )
                    .child(
                        Button::new(format!("file-delete-{}", entry.name))
                            .ghost()
                            .size(px(22.))
                            .rounded(px(4.))
                            .on_click(cx.listener({
                                let entry = entry.clone();
                                move |this, _, _, cx| {
                                    this.request_delete_entry(entry.clone(), cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .child(theme::icon(IconName::Trash, 12., theme::text_muted())),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

pub(super) fn files_preview_panel() -> AnyElement {
    const PREVIEW: [(&str, bool, u64, &str); 5] = [
        ("logs", true, 0, "—"),
        ("deploy", true, 0, "—"),
        ("compose.yaml", false, 1_204, "11-28 09:14"),
        ("README.md", false, 3_418, "11-27 17:42"),
        ("release.tar.gz", false, 48_211_456, "11-29 22:05"),
    ];
    let rows = PREVIEW.iter().map(|(name, is_dir, size, modified)| {
        h_flex()
            .h(px(32.))
            .w_full()
            .px(px(12.))
            .gap(px(9.))
            .items_center()
            .child(theme::icon(
                if *is_dir {
                    IconName::Folder
                } else {
                    file_icon(name)
                },
                16.,
                if *is_dir {
                    theme::warning()
                } else {
                    file_kind_color(name)
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.5))
                    .text_color(if *is_dir {
                        theme::text_body()
                    } else {
                        theme::text_strong()
                    })
                    .child(*name),
            )
            .child(
                div()
                    .w(px(60.))
                    .text_right()
                    .font_family("monospace")
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child(if *is_dir {
                        "—".to_owned()
                    } else {
                        format_size(*size)
                    }),
            )
            .child(
                div()
                    .w(px(88.))
                    .text_right()
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child(*modified),
            )
    });
    v_flex()
        .size_full()
        .min_h(px(0.))
        .bg(theme::canvas())
        .overflow_hidden()
        .child(
            h_flex()
                .h(px(40.))
                .flex_shrink_0()
                .px(px(12.))
                .items_center()
                .gap(px(8.))
                .border_b_1()
                .border_color(theme::hairline_soft())
                .child(
                    div()
                        .text_size(px(14.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child("文件"),
                )
                .child(div().flex_1())
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.))
                        .opacity(0.45)
                        .child(theme::icon(IconName::Upload, 15., theme::text_faint()))
                        .child(theme::icon(IconName::FolderUp, 15., theme::text_faint()))
                        .child(theme::icon(IconName::FolderPlus, 15., theme::text_faint()))
                        .child(theme::icon(IconName::RefreshCw, 15., theme::text_faint()))
                        .child(theme::icon(IconName::ArrowUpDown, 15., theme::text_faint())),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::text_faint())
                        .child("预览"),
                ),
        )
        .child(
            h_flex()
                .h(px(36.))
                .flex_shrink_0()
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .border_b_1()
                .border_color(theme::hairline_soft())
                .child(theme::icon(IconName::ArrowUp, 14., theme::text_faint()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.5))
                        .text_color(theme::text_body())
                        .child("/srv/app"),
                )
                .child(theme::icon(IconName::Star, 14., theme::text_faint())),
        )
        .child(
            h_flex()
                .h(px(26.))
                .flex_shrink_0()
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child("名称"),
                )
                .child(
                    div()
                        .w(px(60.))
                        .text_right()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child("大小"),
                )
                .child(
                    div()
                        .w(px(88.))
                        .text_right()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child("修改时间"),
                ),
        )
        .child(v_flex().id("file-list").children(rows).test_support())
        .child(div().flex_1())
        .child(
            h_flex()
                .h(px(26.))
                .flex_shrink_0()
                .px(px(12.))
                .items_center()
                .border_t_1()
                .border_color(theme::hairline_soft())
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child("5 项 · 预览"),
                ),
        )
        .into_any_element()
}

pub(super) fn join_remote_path(directory: &str, name: &str) -> String {
    let directory = directory.trim_end_matches('/');
    if directory.is_empty() {
        format!("/{name}")
    } else {
        format!("{directory}/{name}")
    }
}

pub(super) fn unique_remote_name(
    entries: &[SftpEntry],
    reserved: &[String],
    desired: &str,
) -> String {
    let taken = |name: &str| {
        entries.iter().any(|entry| entry.name == name)
            || reserved.iter().any(|reserved| reserved == name)
    };
    if !taken(desired) {
        return desired.to_owned();
    }
    let (stem, extension) = match desired.rfind('.') {
        Some(index) if index > 0 => (&desired[..index], &desired[index..]),
        _ => (desired, ""),
    };
    for index in 1..10_000 {
        let candidate = format!("{stem} ({index}){extension}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    format!("{stem}-upload{extension}")
}

pub(super) fn sort_file_entries(entries: &mut [SftpEntry], sort: FileSort) {
    entries.sort_by(|left, right| {
        right.is_dir.cmp(&left.is_dir).then_with(|| match sort {
            FileSort::Name => left.name.to_lowercase().cmp(&right.name.to_lowercase()),
            FileSort::Size => right
                .size
                .cmp(&left.size)
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase())),
            FileSort::Modified => right
                .modified_ms
                .cmp(&left.modified_ms)
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase())),
        })
    });
}

pub(super) fn remember_recent_directory(list: &mut Vec<String>, path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let before = list.clone();
    list.retain(|existing| existing != path);
    list.insert(0, path.to_owned());
    list.truncate(16);
    before != *list
}

pub(super) fn validate_entry_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\0')
    {
        return None;
    }
    Some(trimmed.to_owned())
}

pub(super) fn parse_permission_mode(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    if !(3..=4).contains(&trimmed.len())
        || !trimmed
            .chars()
            .all(|character| matches!(character, '0'..='7'))
    {
        return None;
    }
    u32::from_str_radix(trimmed, 8)
        .ok()
        .filter(|mode| *mode <= 0o7777)
}

pub(super) fn upload_queue_counts(browser: &FileBrowser) -> (usize, usize) {
    let completed = browser
        .uploads
        .iter()
        .filter(|task| matches!(task.status, UploadTaskStatus::Done { .. }))
        .count();
    let failed = browser
        .uploads
        .iter()
        .filter(|task| matches!(task.status, UploadTaskStatus::Failed(_)))
        .count();
    (completed, failed)
}

pub(super) fn upload_status_label(
    local_name: &str,
    sent: u64,
    total: Option<u64>,
    percent: Option<f32>,
) -> String {
    match (total, percent) {
        (Some(total), Some(percent)) if total > 0 => format!(
            "正在上传 {local_name} · {} / {} · {percent:.0}%",
            format_size(sent),
            format_size(total)
        ),
        (Some(total), _) => format!("正在上传 {local_name} · {}", format_size(total)),
        _ => format!("正在上传 {local_name} · {}", format_size(sent)),
    }
}

pub(super) fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub(super) fn format_time_ms(ms: Option<i64>) -> String {
    let Some(ms) = ms else {
        return "—".to_owned();
    };
    let seconds = ms.div_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let remaining = seconds.rem_euclid(86_400);
    let hour = remaining / 3600;
    let minute = (remaining % 3600) / 60;
    let (_, month, day) = civil_from_days(days);
    format!("{month:02}-{day:02} {hour:02}:{minute:02}")
}

pub(super) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = year + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

pub(super) fn is_editable_text_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    if matches!(
        lower.as_str(),
        "dockerfile"
            | "makefile"
            | "readme"
            | "license"
            | "changelog"
            | ".env"
            | ".gitignore"
            | ".editorconfig"
            | "authorized_keys"
            | "known_hosts"
            | "config"
            | "hosts"
            | "crontab"
    ) || lower.starts_with(".env.")
    {
        return true;
    }
    let extension = lower.rsplit('.').next().unwrap_or_default();
    matches!(
        extension,
        "txt"
            | "md"
            | "markdown"
            | "json"
            | "jsonc"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "config"
            | "env"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "rs"
            | "py"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "jsx"
            | "go"
            | "java"
            | "kt"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "hpp"
            | "cs"
            | "rb"
            | "php"
            | "lua"
            | "sql"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "xml"
            | "log"
            | "service"
            | "socket"
            | "timer"
            | "properties"
            | "csv"
            | "tsv"
            | "gitignore"
            | "dockerignore"
            | "editorconfig"
    )
}

pub(super) fn file_icon(name: &str) -> IconName {
    let extension = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    match extension.as_str() {
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" => IconName::FileArchive,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" => IconName::FileImage,
        "rs" | "go" | "py" | "js" | "ts" | "json" | "toml" | "yaml" | "yml" | "sh" | "md"
        | "conf" | "sql" | "html" | "css" => IconName::FileCode,
        _ => IconName::FileText,
    }
}

pub(super) fn file_kind_color(name: &str) -> Hsla {
    let extension = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    match extension.as_str() {
        "yaml" | "yml" | "toml" | "json" | "conf" | "ini" | "cfg" | "properties" => theme::blue(),
        "sh" | "bash" | "zsh" | "py" | "js" | "ts" | "go" | "rs" | "sql" => theme::success(),
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" => theme::warning(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" => theme::violet(),
        "md" | "txt" | "log" | "csv" | "tsv" => theme::text_muted(),
        _ => theme::text_faint(),
    }
}

fn files_icon_button(id: &'static str, icon: IconName, enabled: bool) -> Stateful<Div> {
    let base = div()
        .id(id)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .child(theme::icon(
            icon,
            15.,
            if enabled {
                theme::text_muted()
            } else {
                theme::text_faint().opacity(0.5)
            },
        ));
    if enabled {
        base.cursor_pointer()
            .hover(|style| style.bg(theme::surface_raised()))
    } else {
        base
    }
}

fn files_pane_header(node: Option<&NodeSummary>, mode: &'static str) -> AnyElement {
    h_flex()
        .h(px(40.))
        .flex_shrink_0()
        .px(px(16.))
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(theme::hairline_soft())
        .child(theme::icon(IconName::FileText, 15., theme::text_muted()))
        .child(
            div()
                .text_size(px(13.))
                .font_semibold()
                .text_color(theme::text_body())
                .child("编辑器"),
        )
        .when_some(node, |this, node| {
            this.child(
                div()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.5))
                    .text_color(theme::text_faint())
                    .child(node.name.clone()),
            )
        })
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::text_faint())
                .child(mode),
        )
        .into_any_element()
}
