//! 原生终端工作区：多标签会话、滚动回看、尺寸同步与渲染。

use super::*;

impl OrbitShell {
    pub(super) fn zoom_terminal_font(
        &mut self,
        delta: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = (self.terminal_font_size + delta).clamp(9.0, 20.0);
        if (next - self.terminal_font_size).abs() < f32::EPSILON {
            return;
        }
        self.terminal_font_size = next;
        self.sync_terminal_sizes(window, cx);
        self.persist_terminal_font_size();
        self.model.activity = format!("终端字号 {next:.0}px");
        cx.notify();
    }

    fn persist_terminal_font_size(&self) {
        if let Some(runtime) = self.open_runtime() {
            let size = f64::from(self.terminal_font_size);
            let _ = runtime.update_settings_blocking(move |settings| {
                settings
                    .extra
                    .insert("ui.terminalFontSize".to_owned(), serde_json::json!(size));
            });
        }
    }

    pub(super) fn open_terminal_for_selected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.model.selected().cloned() else {
            return;
        };
        if !node.is_online() {
            self.model.activity = format!("{} 当前离线，无法建立 SSH 会话", node.name);
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        if let Some(index) = self
            .terminal_tabs
            .iter()
            .position(|tab| tab.node_id == node.id)
        {
            let tab = &self.terminal_tabs[index];
            if matches!(
                tab.status,
                TerminalStatus::Connecting | TerminalStatus::Connected
            ) {
                let tab_id = tab.id;
                let focus = tab.focus.clone();
                self.active_terminal = Some(tab_id);
                window.focus(&focus, cx);
                cx.notify();
                return;
            }
            self.restart_terminal_tab(index, &node, window, cx);
            return;
        }

        let (cols, rows) =
            terminal_size_for_window(window, self.sidebar_width(), self.terminal_font_size);
        let Some((emulator, snapshot)) = new_terminal_emulator(cols, rows) else {
            return;
        };
        let focus = cx.focus_handle();
        let tab_id = self.next_terminal_id;
        self.next_terminal_id += 1;
        self.terminal_tabs.push(LiveTerminal {
            id: tab_id,
            node_id: node.id.clone(),
            node_name: node.name.clone(),
            endpoint: node.endpoint(),
            emulator,
            snapshot,
            scroll_remainder: 0.,
            session: None,
            status: TerminalStatus::Connecting,
            focus: focus.clone(),
            grid_bounds: Default::default(),
            selection: None,
            search: None,
            pending_commands: Vec::new(),
            output_log: String::new(),
            output_log_chars: 0,
            output_log_truncated: false,
            session_generation: 0,
        });
        self.active_terminal = Some(tab_id);
        window.focus(&focus, cx);
        self.start_terminal_io(tab_id, node.id.clone(), (cols, rows), runtime, cx);
        cx.notify();
    }

    pub(super) fn restart_terminal_tab(
        &mut self,
        index: usize,
        node: &NodeSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let (cols, rows) =
            terminal_size_for_window(window, self.sidebar_width(), self.terminal_font_size);
        let Some((emulator, snapshot)) = new_terminal_emulator(cols, rows) else {
            return;
        };
        let (tab_id, focus) = {
            let tab = &mut self.terminal_tabs[index];
            if let Some(session) = tab.session.take() {
                session.close();
            }
            tab.node_name = node.name.clone();
            tab.endpoint = node.endpoint();
            tab.emulator = emulator;
            tab.snapshot = snapshot;
            tab.scroll_remainder = 0.;
            tab.status = TerminalStatus::Connecting;
            (tab.id, tab.focus.clone())
        };
        self.active_terminal = Some(tab_id);
        window.focus(&focus, cx);
        self.start_terminal_io(tab_id, node.id.clone(), (cols, rows), runtime, cx);
        cx.notify();
    }

    pub(super) fn start_terminal_io(
        &mut self,
        tab_id: u64,
        node_id: String,
        size: (u16, u16),
        runtime: NativeRuntime,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self
            .terminal_tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| {
                tab.session_generation = tab.session_generation.wrapping_add(1);
                tab.session_generation
            })
        else {
            return;
        };
        let node_name = self
            .terminal_tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.node_name.clone())
            .unwrap_or_default();
        self.model.activity = format!("正在建立 {node_name} 的 SSH 会话…");
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.open_terminal_blocking(&node_id, size.0, size.1) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let started = this.update(cx, |this, cx| {
                let Some(tab) = this.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
                    if let Ok(session) = result {
                        session.close();
                    }
                    return false;
                };
                if tab.session_generation != generation {
                    if let Ok(session) = result {
                        session.close();
                    }
                    return false;
                };
                match result {
                    Ok(session) => {
                        for payload in tab.pending_commands.drain(..) {
                            session.send_input(payload.into_bytes());
                        }
                        tab.session = Some(session);
                        true
                    }
                    Err(error) => {
                        tab.status = TerminalStatus::Failed(format!(
                            "无法建立 SSH 会话 ({}): {error}",
                            error.code()
                        ));
                        this.model.activity =
                            format!("{node_name} 会话失败 ({}): {error}", error.code());
                        cx.notify();
                        false
                    }
                }
            });
            if let Ok(true) = started {
                let _ = this.update(cx, |this, cx| {
                    this.start_terminal_pump(tab_id, generation, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn start_terminal_pump(
        &mut self,
        tab_id: u64,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(25))
                    .await;
                let Ok(keep_going) = this.update(cx, |this, cx| {
                    this.pump_terminal_events(tab_id, generation, cx)
                }) else {
                    break;
                };
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn pump_terminal_events(
        &mut self,
        tab_id: u64,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        let (events, closed, node_name) = {
            let Some(tab) = self.terminal_tabs.iter().find(|tab| tab.id == tab_id) else {
                return false;
            };
            if tab.session_generation != generation {
                return false;
            }
            let Some(session) = tab.session.as_ref() else {
                return true;
            };
            (session.drain(), session.is_closed(), tab.node_name.clone())
        };
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return false;
        };

        let mut changed = false;
        let mut activity: Option<String> = None;
        let mut terminal_ended = false;
        for event in events {
            match event {
                TerminalSessionEvent::Connected => {
                    live.status = TerminalStatus::Connected;
                    activity = Some(format!("{node_name} 已连接 · SSH 会话就绪"));
                    changed = true;
                }
                TerminalSessionEvent::Data(data) => {
                    let cleaned = clean_terminal_output(&data);
                    let added = cleaned.chars().count();
                    let removed = push_bounded_session_log(
                        &mut live.output_log,
                        &cleaned,
                        &mut live.output_log_truncated,
                    );
                    live.output_log_chars = live.output_log_chars + added - removed;
                    live.emulator.feed(&data);
                    changed = true;
                }
                TerminalSessionEvent::Exited(code) => {
                    live.status = TerminalStatus::Closed;
                    activity = Some(match code {
                        Some(code) => format!("{node_name} 会话已退出 · exit {code}"),
                        None => format!("{node_name} 会话已退出"),
                    });
                    changed = true;
                }
                TerminalSessionEvent::Error(message) => {
                    live.status = TerminalStatus::Failed(message.clone());
                    activity = Some(format!("{node_name} 终端错误: {message}"));
                    changed = true;
                    terminal_ended = true;
                }
                TerminalSessionEvent::Closed => {
                    if !matches!(live.status, TerminalStatus::Failed(_)) {
                        live.status = TerminalStatus::Closed;
                        activity = Some(format!("{node_name} 会话已结束"));
                    }
                    changed = true;
                    terminal_ended = true;
                }
            }
        }
        if changed {
            live.selection = None;
            live.snapshot = live.emulator.snapshot();
        }
        let refresh_search = changed
            && live
                .search
                .as_ref()
                .is_some_and(|search| !search.query.is_empty());
        if let Some(message) = activity {
            self.model.activity = message;
        }
        if changed {
            cx.notify();
        }
        if refresh_search {
            self.refresh_terminal_search(tab_id, false, cx);
        }
        !terminal_ended && !closed
    }

    pub(super) fn close_terminal_tab(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if let Some(index) = self.terminal_tabs.iter().position(|tab| tab.id == tab_id) {
            let removed = self.terminal_tabs.remove(index);
            if let Some(session) = removed.session.as_ref() {
                session.close();
            }
            if self.active_terminal == Some(tab_id) {
                self.active_terminal = self
                    .terminal_tabs
                    .get(index)
                    .or_else(|| self.terminal_tabs.last())
                    .map(|tab| tab.id);
            }
            self.model.activity = format!("已关闭 {} 的终端标签", removed.node_name);
            cx.notify();
        }
    }

    pub(super) fn close_terminal_session(&mut self, cx: &mut Context<Self>) {
        if let Some(tab_id) = self.active_terminal {
            self.close_terminal_tab(tab_id, cx);
        }
    }

    pub(super) fn reconnect_terminal_tab(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.terminal_tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        let node_id = self.terminal_tabs[index].node_id.clone();
        let Some(node) = self
            .model
            .nodes
            .iter()
            .find(|node| node.id == node_id)
            .cloned()
        else {
            if let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) {
                tab.status = TerminalStatus::Failed("节点已从工作区删除".to_owned());
            }
            cx.notify();
            return;
        };
        self.restart_terminal_tab(index, &node, window, cx);
    }

    pub(super) fn handle_terminal_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.to_ascii_lowercase();
        let copy_shortcut = key == "c"
            && ((modifiers.platform && !modifiers.control)
                || (modifiers.control && modifiers.shift));
        if copy_shortcut {
            self.copy_terminal_selection(cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if modifiers.shift && !modifiers.control && !modifiers.alt && !modifiers.platform {
            let handled = match key.as_str() {
                "pageup" => {
                    live.emulator.scroll_page_up();
                    true
                }
                "pagedown" => {
                    live.emulator.scroll_page_down();
                    true
                }
                "home" => {
                    live.emulator.scroll_to_top();
                    true
                }
                "end" => {
                    live.emulator.scroll_to_bottom();
                    true
                }
                _ => false,
            };
            if handled {
                live.scroll_remainder = 0.;
                live.snapshot = live.emulator.snapshot();
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if !matches!(
            live.status,
            TerminalStatus::Connected | TerminalStatus::Connecting
        ) {
            return;
        }
        let paste_shortcut = (modifiers.platform && key == "v")
            || (modifiers.control && modifiers.shift && key == "v");
        if paste_shortcut {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                snap_terminal_to_bottom(live);
                let mut payload = text.replace("\r\n", "\r").replace('\n', "\r");
                if live.snapshot.bracketed_paste {
                    payload = format!("\x1b[200~{payload}\x1b[201~");
                }
                if let Some(session) = live.session.as_ref() {
                    session.send_input(payload.into_bytes());
                }
            }
            cx.stop_propagation();
            return;
        }
        if modifiers.platform {
            return;
        }
        if let Some(bytes) =
            terminal_bytes_for_keystroke(&event.keystroke, live.snapshot.application_cursor)
        {
            snap_terminal_to_bottom(live);
            if let Some(session) = live.session.as_ref() {
                session.send_input(bytes);
            }
            cx.stop_propagation();
        }
    }

    pub(super) fn begin_terminal_selection(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        let cell_width = {
            let mono = cx.theme().mono_font_family.clone();
            mono_cell_width(mono.as_ref(), self.terminal_font_size)
        };
        let row_height = terminal_row_height_for_font(self.terminal_font_size);
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(bounds) = live.grid_bounds.get() else {
            return;
        };
        let Some(point) =
            terminal_point_in_bounds(bounds, position, &live.snapshot, cell_width, row_height)
        else {
            return;
        };
        live.selection = Some(TerminalSelection {
            anchor: point,
            focus: point,
        });
        cx.notify();
    }

    pub(super) fn update_terminal_selection(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        let cell_width = {
            let mono = cx.theme().mono_font_family.clone();
            mono_cell_width(mono.as_ref(), self.terminal_font_size)
        };
        let row_height = terminal_row_height_for_font(self.terminal_font_size);
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if live.selection.is_none() {
            return;
        }
        let Some(bounds) = live.grid_bounds.get() else {
            return;
        };
        let Some(point) =
            terminal_point_in_bounds(bounds, position, &live.snapshot, cell_width, row_height)
        else {
            return;
        };
        if let Some(selection) = live.selection.as_mut()
            && selection.focus != point
        {
            selection.focus = point;
            cx.notify();
        }
    }

    pub(super) fn terminal_selection_text(&self) -> Option<String> {
        let tab_id = self.active_terminal?;
        let live = self.terminal_tabs.iter().find(|tab| tab.id == tab_id)?;
        let selection = live.selection?;
        let (start, end) = selection.ordered();
        let rows = usize::from(live.snapshot.size.rows);
        let cols = usize::from(live.snapshot.size.cols);
        if rows == 0 || cols == 0 {
            return None;
        }
        let start_row = start.0.min(rows - 1);
        let end_row = end.0.min(rows - 1);
        let mut lines = Vec::with_capacity(end_row.saturating_sub(start_row) + 1);
        for row in start_row..=end_row {
            let first_column = if row == start_row {
                start.1.min(cols - 1)
            } else {
                0
            };
            let last_column = if row == end_row {
                end.1.min(cols - 1)
            } else {
                cols - 1
            };
            let mut line = String::new();
            for column in first_column..=last_column {
                line.push(
                    live.snapshot
                        .cell(row, column)
                        .map(normalized_cell_char)
                        .unwrap_or(' '),
                );
            }
            lines.push(line.trim_end().to_owned());
        }
        Some(lines.join("\n"))
    }

    pub(super) fn copy_terminal_selection(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.terminal_selection_text() else {
            self.model.activity = "当前没有可复制的终端选区".to_owned();
            return;
        };
        let count = text.chars().count();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.model.activity = format!("已复制终端选区 · {count} 个字符");
    }

    pub(super) fn toggle_terminal_search(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if let Some(search) = tab.search.as_ref() {
            let input = search.input.clone();
            input.update(cx, |state, cx| state.focus(window, cx));
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索终端输出"));
        let subscription = cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh_terminal_search(tab_id, true, cx);
            }
        });
        tab.search = Some(TerminalSearch {
            input: input.clone(),
            _subscription: subscription,
            query: String::new(),
            matches: Vec::new(),
            active: None,
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn close_terminal_search(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        tab.search = None;
        let focus = tab.focus.clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn refresh_terminal_search(
        &mut self,
        tab_id: u64,
        jump: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(search) = tab.search.as_ref() else {
            return;
        };
        let query = search.input.read(cx).value().to_string();
        let query_changed = search.query != query;
        let current_active = search.active;
        let matches = tab.emulator.search(&query, true);
        let active = if matches.is_empty() {
            None
        } else if query_changed {
            Some(0)
        } else {
            Some(current_active.unwrap_or(0).min(matches.len() - 1))
        };
        if jump && let Some(index) = active {
            let target = matches[index];
            if tab.emulator.scroll_to_line(target.line) {
                tab.snapshot = tab.emulator.snapshot();
                tab.selection = None;
            }
        }
        if let Some(search) = tab.search.as_mut() {
            search.query = query;
            search.matches = matches;
            search.active = active;
        }
        cx.notify();
    }

    pub(super) fn jump_terminal_search(
        &mut self,
        tab_id: u64,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(search) = tab.search.as_mut() else {
            return;
        };
        if search.matches.is_empty() {
            return;
        }
        let count = search.matches.len();
        let next = match (search.active, forward) {
            (Some(index), true) => (index + 1) % count,
            (Some(index), false) => (index + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        search.active = Some(next);
        let target = search.matches[next];
        if tab.emulator.scroll_to_line(target.line) {
            tab.snapshot = tab.emulator.snapshot();
            tab.selection = None;
        }
        cx.notify();
    }

    pub(super) fn handle_terminal_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let row_height = terminal_row_height_for_font(self.terminal_font_size);
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if live.snapshot.alternate_screen
            || !matches!(
                live.status,
                TerminalStatus::Connected | TerminalStatus::Connecting
            )
        {
            return;
        }
        let pixels = match event.delta {
            ScrollDelta::Pixels(delta) => delta.y.as_f32(),
            ScrollDelta::Lines(delta) => delta.y * row_height,
        };
        if pixels == 0. {
            return;
        }
        if live.snapshot.display_offset == 0 && pixels < 0. {
            live.scroll_remainder = 0.;
            return;
        }
        let total = live.scroll_remainder + pixels;
        let lines = (total / row_height).trunc();
        if lines == 0. {
            live.scroll_remainder = total;
            return;
        }
        let lines = lines as i32;
        live.scroll_remainder = total - lines as f32 * row_height;
        let before = live.snapshot.display_offset;
        live.emulator.scroll_display(lines);
        live.snapshot = live.emulator.snapshot();
        live.selection = None;
        if live.snapshot.display_offset == before
            || (live.snapshot.display_offset == 0 && lines < 0)
        {
            live.scroll_remainder = 0.;
        }
        cx.notify();
    }

    pub(super) fn scroll_active_terminal_to_bottom(&mut self, cx: &mut Context<Self>) {
        let Some(tab_id) = self.active_terminal else {
            return;
        };
        let Some(live) = self.terminal_tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        snap_terminal_to_bottom(live);
        cx.notify();
    }

    pub(super) fn sync_terminal_sizes(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (cols, rows) =
            terminal_size_for_window(window, self.sidebar_width(), self.terminal_font_size);
        let mut changed = false;
        for tab in &mut self.terminal_tabs {
            if tab.snapshot.size.cols == cols && tab.snapshot.size.rows == rows {
                continue;
            }
            let Ok(size) = TerminalSize::new(cols, rows) else {
                continue;
            };
            if tab.emulator.resize(size).is_err() {
                continue;
            }
            if let Some(session) = tab.session.as_ref() {
                let _ = session.resize(cols, rows);
            }
            tab.snapshot = tab.emulator.snapshot();
            tab.scroll_remainder = 0.;
            tab.selection = None;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    pub(super) fn terminal_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.model.selected().cloned();
        let online = selected.as_ref().is_some_and(NodeSummary::is_online);
        let active = self
            .active_terminal
            .and_then(|id| self.terminal_tabs.iter().find(|tab| tab.id == id));

        let body = if let Some(tab) = active {
            self.terminal_window(&tab.node_name, &tab.endpoint, &tab.snapshot, Some(tab), cx)
        } else if let Some(node) = selected.as_ref() {
            if !online {
                offline_terminal_gate()
            } else if self.is_runtime_open() {
                self.terminal_ready_panel(node, cx)
            } else {
                self.terminal_window(
                    &node.name,
                    &node.endpoint(),
                    &self.terminal_preview,
                    None,
                    cx,
                )
            }
        } else {
            offline_terminal_gate()
        };

        let multiple_tabs = self.terminal_tabs.len() > 1;
        h_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .bg(theme::terminal_bg())
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .when(multiple_tabs, |this| {
                        this.child(self.terminal_tab_bar(online, cx))
                    })
                    .child(body),
            )
            .child(self.session_rail(cx))
            .into_any_element()
    }

    pub(super) fn terminal_tab_bar(
        &self,
        selected_online: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_open = selected_online && self.is_runtime_open();
        let mut bar = h_flex()
            .flex_shrink_0()
            .h(px(34.))
            .px(px(8.))
            .items_center()
            .gap(px(4.))
            .bg(theme::terminal_bg())
            .border_b_1()
            .border_color(theme::hairline_soft());
        for tab in &self.terminal_tabs {
            let active = self.active_terminal == Some(tab.id);
            let status = match &tab.status {
                TerminalStatus::Connecting => theme::warning(),
                TerminalStatus::Connected => theme::success(),
                TerminalStatus::Closed => theme::text_faint(),
                TerminalStatus::Failed(_) => theme::danger(),
            };
            let tab_id = tab.id;
            let node_id = tab.node_id.clone();
            bar = bar.child(
                div()
                    .id(format!("terminal-tab-{node_id}"))
                    .h(px(26.))
                    .px(px(9.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .rounded(px(7.))
                    .bg(if active {
                        theme::tab_active()
                    } else {
                        theme::transparent()
                    })
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::tab_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(tab) = this.terminal_tabs.iter().find(|tab| tab.id == tab_id) {
                            let focus = tab.focus.clone();
                            this.active_terminal = Some(tab_id);
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                    }))
                    .child(div().size(px(6.)).rounded(px(999.)).bg(status))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(if active {
                                theme::text_strong()
                            } else {
                                theme::text_muted()
                            })
                            .child(tab.node_name.clone()),
                    )
                    .child(
                        div()
                            .id(format!("terminal-tab-close-{node_id}"))
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::tab_close_hot()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_terminal_tab(tab_id, cx);
                                cx.stop_propagation();
                            }))
                            .child(theme::icon(IconName::X, 11., theme::text_muted()))
                            .test_support(),
                    )
                    .test_support(),
            );
        }
        bar.child(
            div()
                .id("new-terminal-tab")
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|style| style.bg(theme::tab_hover()))
                .when(can_open, |this| {
                    this.on_click(cx.listener(|this, _, window, cx| {
                        this.open_terminal_for_selected(window, cx);
                    }))
                })
                .child(theme::icon(
                    IconName::Plus,
                    14.,
                    if can_open {
                        theme::text_muted()
                    } else {
                        theme::text_faint()
                    },
                ))
                .test_support(),
        )
        .into_any_element()
    }

    pub(super) fn terminal_ready_panel(
        &self,
        node: &NodeSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(theme::terminal_bg())
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(icon_tile(IconName::SquareTerminal, theme::text_muted(), 48.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child(format!("连接 {}", node.name)),
            )
            .child(
                div()
                    .max_w(px(430.))
                    .text_center()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child("将通过已固定的主机指纹建立 SSH PTY 会话。连接后点击终端即可输入，支持方向键、Tab、Ctrl 组合键与粘贴。"),
            )
            .child(
                Button::new("start-terminal-session")
                    .primary()
                    .h(px(36.))
                    .px(px(16.))
                    .rounded(px(9.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_terminal_for_selected(window, cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(
                                IconName::SquareTerminal,
                                14.,
                                theme::primary_ink(),
                            ))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_semibold()
                                    .text_color(theme::primary_ink())
                                    .child("启动 SSH 会话"),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn terminal_search_bar(
        &self,
        tab_id: u64,
        search: &TerminalSearch,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let match_label = if search.query.is_empty() {
            "输入关键词".to_owned()
        } else if search.matches.is_empty() {
            "无匹配".to_owned()
        } else {
            format!(
                "{}/{}",
                search.active.unwrap_or(0).min(search.matches.len() - 1) + 1,
                search.matches.len()
            )
        };
        h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(6.))
            .items_center()
            .bg(theme::surface_raised())
            .border_b_1()
            .border_color(theme::hairline())
            .child(
                Input::new(&search.input)
                    .id("terminal-search-input")
                    .w(px(250.)),
            )
            .child(
                div()
                    .w(px(64.))
                    .text_size(px(10.))
                    .text_color(if search.query.is_empty() || !search.matches.is_empty() {
                        theme::text_faint()
                    } else {
                        theme::warning()
                    })
                    .child(match_label),
            )
            .child(
                Button::new("terminal-search-prev")
                    .ghost()
                    .h(px(24.))
                    .px(px(6.))
                    .rounded(px(5.))
                    .disabled(search.matches.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jump_terminal_search(tab_id, false, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_body())
                            .child("上一个"),
                    ),
            )
            .child(
                Button::new("terminal-search-next")
                    .ghost()
                    .h(px(24.))
                    .px(px(6.))
                    .rounded(px(5.))
                    .disabled(search.matches.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jump_terminal_search(tab_id, true, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_body())
                            .child("下一个"),
                    ),
            )
            .child(div().flex_1())
            .child(
                Button::new("terminal-search-close")
                    .ghost()
                    .h(px(24.))
                    .px(px(6.))
                    .rounded(px(5.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_terminal_search(tab_id, window, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child("关闭"),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn terminal_window(
        &self,
        node_name: &str,
        endpoint: &str,
        snapshot: &TerminalSnapshot,
        live: Option<&LiveTerminal>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let reconnect_tab = live.map(|tab| tab.id);
        let grid_bounds = live.map(|tab| tab.grid_bounds.clone());
        let selection = live.and_then(|tab| tab.selection);
        let search_state = live.and_then(|tab| tab.search.as_ref());
        let font_size = self.terminal_font_size;
        let row_height = terminal_row_height_for_font(font_size);
        let lines = terminal_lines(snapshot, &mono, font_size, row_height);
        let screen_text = snapshot_plain_text(snapshot);
        let cols = usize::from(snapshot.size.cols);
        let rows = usize::from(snapshot.size.rows);
        let cell_width = mono_cell_width(mono.as_ref(), font_size);
        let cursor_row = snapshot.cursor.line + i32::try_from(snapshot.display_offset).unwrap_or(0);
        let show_cursor = snapshot.cursor.visible
            && cursor_row >= 0
            && (cursor_row as usize) < rows
            && snapshot.cursor.column < cols
            && live.is_none_or(|live| {
                matches!(
                    live.status,
                    TerminalStatus::Connecting | TerminalStatus::Connected
                )
            });
        let (tab_dot, footer_dot, footer_text, footer_failed) = match live {
            None => (
                theme::success(),
                theme::success(),
                "UTF-8 · xterm-256color · 演示会话".to_owned(),
                false,
            ),
            Some(live) => match &live.status {
                TerminalStatus::Connecting => (
                    theme::warning(),
                    theme::warning(),
                    "正在建立 SSH 会话…".to_owned(),
                    false,
                ),
                TerminalStatus::Connected => (
                    theme::success(),
                    theme::success(),
                    "SSH 已连接 · UTF-8 · xterm-256color".to_owned(),
                    false,
                ),
                TerminalStatus::Closed => (
                    theme::text_faint(),
                    theme::text_faint(),
                    "会话已结束".to_owned(),
                    false,
                ),
                TerminalStatus::Failed(message) => {
                    (theme::danger(), theme::danger(), message.clone(), true)
                }
            },
        };
        let status_overlay = match live.map(|live| &live.status) {
            Some(TerminalStatus::Connecting) => Some((
                IconName::SquareTerminal,
                theme::warning(),
                "正在建立 SSH 会话…".to_owned(),
                "正在通过已固定的主机指纹连接节点。".to_owned(),
                false,
            )),
            Some(TerminalStatus::Closed) => Some((
                IconName::SquareTerminal,
                theme::text_muted(),
                "会话已结束".to_owned(),
                "终端输出保持不变，可重新连接后继续操作。".to_owned(),
                true,
            )),
            Some(TerminalStatus::Failed(message)) => Some((
                IconName::CircleAlert,
                theme::danger(),
                "无法建立 SSH 会话".to_owned(),
                message
                    .strip_prefix("无法建立 SSH 会话 ")
                    .unwrap_or(message)
                    .to_owned(),
                true,
            )),
            _ => None,
        };

        let surface = div()
            .id("terminal-surface")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .p(px(16.));
        let surface = if let Some(live) = live {
            let focus = live.focus.clone();
            surface
                .track_focus(&focus)
                .key_context("Terminal")
                .cursor_text()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                    this.handle_terminal_key(event, cx);
                }))
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
                    this.handle_terminal_scroll(event, cx);
                    cx.stop_propagation();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        window.focus(&focus, cx);
                        this.begin_terminal_selection(event.position, cx);
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    if event.dragging() {
                        this.update_terminal_selection(event.position, cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseUpEvent, _, cx| {
                        this.update_terminal_selection(event.position, cx);
                    }),
                )
        } else {
            surface
        };

        v_flex()
            .id("terminal-preview")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(theme::terminal_bg())
            .child(
                h_flex()
                    .h(px(34.))
                    .flex_shrink_0()
                    .px(px(14.))
                    .gap(px(10.))
                    .items_center()
                    .bg(theme::terminal_bg())
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(div().size(px(6.)).rounded(px(999.)).bg(tab_dot))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child(node_name.to_owned()),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child(endpoint.to_owned()),
                    )
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(theme::surface())
                            .text_size(px(9.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child("SSH"),
                    )
                    .child(div().flex_1())
                    .when_some(reconnect_tab, |this, tab_id| {
                        this.child(
                            div()
                                .id("terminal-search-open")
                                .h(px(24.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_terminal_search(tab_id, window, cx);
                                }))
                                .child(theme::icon(IconName::Search, 13., theme::text_muted()))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme::text_muted())
                                        .child("查找"),
                                )
                                .test_support(),
                        )
                    })
                    .when(self.active_terminal.is_some(), |this| {
                        this.child(
                            div()
                                .id("close-terminal-session")
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::surface_raised()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_terminal_session(cx);
                                }))
                                .child(theme::icon(IconName::X, 13., theme::text_muted()))
                                .test_support(),
                        )
                    })
                    .child(
                        div()
                            .id("terminal-copy-screen")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::surface_raised()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    screen_text.clone(),
                                ));
                                this.model.activity = format!(
                                    "已复制终端屏幕（{} 字符）",
                                    screen_text.chars().count()
                                );
                                cx.notify();
                            }))
                            .child(theme::icon(IconName::Copy, 13., theme::text_muted()))
                            .test_support(),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .id("terminal-font-dec")
                                    .size(px(22.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.zoom_terminal_font(-1.0, window, cx);
                                    }))
                                    .child(theme::icon(IconName::Minus, 12., theme::text_muted()))
                                    .test_support(),
                            )
                            .child(
                                div()
                                    .w(px(38.))
                                    .text_center()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child(format!("{font_size:.0}px")),
                            )
                            .child(
                                div()
                                    .id("terminal-font-inc")
                                    .size(px(22.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.zoom_terminal_font(1.0, window, cx);
                                    }))
                                    .child(theme::icon(IconName::Plus, 12., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child(format!(
                                "{}×{}",
                                snapshot.size.cols, snapshot.size.rows
                            )),
                    ),
            )
            .when_some(search_state, |this, search| {
                let tab_id = reconnect_tab.expect("search belongs to a live terminal");
                this.child(self.terminal_search_bar(tab_id, search, cx))
            })
            .child(
                surface
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .when_some(grid_bounds, |this, slot| {
                                this.child(
                                    gpui::canvas(
                                        move |bounds, _, _| slot.set(Some(bounds)),
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                            })
                            .children(lines)
                            .when_some(selection, |this, selection| {
                                this.children(terminal_selection_overlays(
                                    selection,
                                    snapshot,
                                    cell_width,
                                    row_height,
                                ))
                            })
                            .when_some(search_state, |this, search| {
                                this.children(terminal_search_overlays(
                                    &search.matches,
                                    search.active,
                                    snapshot,
                                    cell_width,
                                    row_height,
                                ))
                            })
                            .when(show_cursor, |this| {
                                this.child(
                                    div()
                                        .absolute()
                                        .left(px(snapshot.cursor.column as f32 * cell_width))
                                        .top(px(cursor_row as f32 * row_height))
                                        .w(px(cell_width))
                                        .h(px(row_height - 1.))
                                        .rounded(px(2.))
                                        .bg(theme::accent().opacity(0.22))
                                        .border_1()
                                        .border_color(theme::accent()),
                                )
                            })
                            .when_some(
                                status_overlay,
                                |this, (icon, tone, title, detail, retry)| {
                                    this.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                v_flex()
                                                    .items_center()
                                                    .gap(px(8.))
                                                    .max_w(px(480.))
                                                    .child(icon_tile(icon, tone, 40.))
                                                    .child(
                                                        div()
                                                            .text_size(px(14.))
                                                            .font_semibold()
                                                            .text_color(theme::text_strong())
                                                            .child(title),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_center()
                                                            .text_size(px(10.5))
                                                            .text_color(theme::text_muted())
                                                            .child(detail),
                                                    )
                                                    .when(retry, |this| {
                                                        this.child(
                                                            Button::new("reconnect-terminal")
                                                                .outline()
                                                                .h(px(30.))
                                                                .px(px(12.))
                                                                .rounded(px(8.))
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        if let Some(tab_id) =
                                                                            reconnect_tab
                                                                        {
                                                                            this.reconnect_terminal_tab(
                                                                                tab_id, window, cx,
                                                                            );
                                                                        }
                                                                    },
                                                                ))
                                                                .child(
                                                                    h_flex()
                                                                        .items_center()
                                                                        .gap(px(6.))
                                                                        .child(theme::icon(
                                                                            IconName::RefreshCw,
                                                                            12.,
                                                                            theme::text_body(),
                                                                        ))
                                                                        .child(
                                                                            div()
                                                                                .text_size(px(11.5))
                                                                                .font_medium()
                                                                                .text_color(
                                                                                    theme::text_body(),
                                                                                )
                                                                                .child("重新连接"),
                                                                        ),
                                                                ),
                                                        )
                                                    }),
                                            ),
                                    )
                                },
                            ),
                    )
                    .test_support(),
            )
            .child(
                h_flex()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(14.))
                    .gap(px(12.))
                    .items_center()
                    .bg(theme::terminal_bg())
                    .border_t_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .font_family(mono)
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(endpoint.to_owned()),
                    )
                    .child(div().size(px(6.)).rounded(px(999.)).bg(footer_dot))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(if footer_failed {
                                theme::danger()
                            } else {
                                theme::text_faint()
                            })
                            .child(footer_text),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .id("terminal-open-snippets")
                                    .h(px(20.))
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.enter_section(AppSection::Snippets, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme::text_faint())
                                            .child("快捷指令"),
                                    )
                                    .test_support(),
                            )
                            .child(
                                div()
                                    .id("terminal-open-logs")
                                    .h(px(20.))
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.enter_section(AppSection::Logs, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme::text_faint())
                                            .child("会话日志"),
                                    )
                                    .test_support(),
                            ),
                    )
                    .when(snapshot.display_offset > 0, |this| {
                        this.child(
                            h_flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .font_medium()
                                        .text_color(theme::accent())
                                        .child(format!(
                                            "回看 · 距最新 {} 行",
                                            snapshot.display_offset
                                        )),
                                )
                                .child(
                                    Button::new("terminal-scroll-bottom")
                                        .ghost()
                                        .h(px(22.))
                                        .px(px(6.))
                                        .rounded(px(5.))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.scroll_active_terminal_to_bottom(cx);
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme::text_body())
                                                .child("回到最新"),
                                        ),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}

pub(super) fn demo_terminal_snapshot() -> TerminalSnapshot {
    let mut terminal = TerminalEmulator::new(TerminalConfig {
        size: TerminalSize::new(100, 18).expect("terminal size"),
        scrollback: 2_000,
    })
    .expect("terminal");
    terminal.feed(
        concat!(
            "\x1b[32mops@edge-gateway-01\x1b[0m:~$ uname -a\r\n",
            "Linux edge-gateway-01 6.8.0-orbitdesk #1 SMP x86_64 GNU/Linux\r\n",
            "\x1b[32mops@edge-gateway-01\x1b[0m:~$ systemctl --failed\r\n",
            "  UNIT LOAD ACTIVE SUB DESCRIPTION\r\n",
            "0 loaded units listed.\r\n",
            "\x1b[32mops@edge-gateway-01\x1b[0m:~$ docker ps --format 'table {{.Names}}\\t{{.Status}}'\r\n",
            "NAMES              STATUS\r\n",
            "gateway-proxy      Up 18 days\r\n",
            "metrics-agent      Up 18 days\r\n",
            "\x1b[32mops@edge-gateway-01\x1b[0m:~$ df -h /\r\n",
            "Filesystem      Size  Used Avail Use% Mounted on\r\n",
            "/dev/vda1        80G   31G   49G  39% /\r\n",
            "\x1b[32mops@edge-gateway-01\x1b[0m:~$ _",
        )
        .as_bytes(),
    );
    terminal.snapshot()
}

pub(super) const MAX_SESSION_LOG_BYTES: usize = 200_000;

/// Turns raw terminal output into plain text for the session log: strips CSI/OSC
/// escape sequences, applies carriage-return line overwrites and backspaces.
pub(super) fn clean_terminal_output(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    for next in chars.by_ref() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some('(') | Some(')') | Some('*') | Some('+') => {
                    chars.next();
                }
                _ => {}
            },
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    let line_start = output.rfind('\n').map_or(0, |index| index + 1);
                    output.truncate(line_start);
                }
            }
            '\u{8}' => {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.pop();
                }
            }
            '\u{7}' | '\u{b}' | '\u{c}' => {}
            other => output.push(other),
        }
    }
    output
}

pub(super) fn push_bounded_session_log(
    log: &mut String,
    chunk: &str,
    truncated: &mut bool,
) -> usize {
    if chunk.is_empty() {
        return 0;
    }
    log.push_str(chunk);
    if log.len() > MAX_SESSION_LOG_BYTES {
        let mut cut = log.len() - MAX_SESSION_LOG_BYTES;
        while !log.is_char_boundary(cut) {
            cut += 1;
        }
        let removed_chars = log[..cut].chars().count();
        log.drain(..cut);
        *truncated = true;
        return removed_chars;
    }
    0
}

pub(super) fn snapshot_plain_text(snapshot: &TerminalSnapshot) -> String {
    let columns = usize::from(snapshot.size.cols);
    let rows = usize::from(snapshot.size.rows);
    let mut lines = Vec::with_capacity(rows);
    for row in 0..rows {
        let mut line = String::new();
        for column in 0..columns {
            let Some(cell) = snapshot.cell(row, column) else {
                break;
            };
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                continue;
            }
            line.push(if cell.character == '\0' {
                ' '
            } else {
                cell.character
            });
            line.extend(cell.zerowidth.iter());
        }
        lines.push(line.trim_end().to_owned());
    }
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

pub(super) fn terminal_size_for_window(
    window: &Window,
    sidebar_width: f32,
    font_size: f32,
) -> (u16, u16) {
    let bounds = window.bounds();
    let available_width = f32::from(bounds.size.width) - sidebar_width - 8.0 - 44.0 - 32.0;
    let available_height = f32::from(bounds.size.height) - 40.0 - 8.0 - 34.0 - 26.0 - 32.0;
    let cell_width = font_size * 0.608;
    let row_height = terminal_row_height_for_font(font_size);
    let cols = ((available_width / cell_width).floor() as i64).clamp(40, 240) as u16;
    let rows = ((available_height / row_height).floor() as i64).clamp(6, 80) as u16;
    (cols, rows)
}

pub(super) fn terminal_row_height_for_font(font_size: f32) -> f32 {
    (font_size * 1.68).round().max(14.0)
}

pub(super) fn new_terminal_emulator(
    cols: u16,
    rows: u16,
) -> Option<(TerminalEmulator, TerminalSnapshot)> {
    let size = TerminalSize::new(cols, rows).ok()?;
    let emulator = TerminalEmulator::new(TerminalConfig {
        size,
        scrollback: 10_000,
    })
    .ok()?;
    let snapshot = emulator.snapshot();
    Some((emulator, snapshot))
}

pub(super) fn snap_terminal_to_bottom(live: &mut LiveTerminal) {
    live.selection = None;
    if live.snapshot.display_offset == 0 {
        return;
    }
    live.emulator.scroll_to_bottom();
    live.scroll_remainder = 0.;
    live.snapshot = live.emulator.snapshot();
}

pub(super) fn terminal_bytes_for_keystroke(
    keystroke: &Keystroke,
    application_cursor: bool,
) -> Option<Vec<u8>> {
    let modifiers = keystroke.modifiers;
    let key = keystroke.key.as_str();
    let lower = key.to_ascii_lowercase();

    if modifiers.control && !modifiers.alt {
        let control = match lower.as_str() {
            "space" | "@" | "2" => Some(0x00),
            "[" | "3" => Some(0x1b),
            "\\" | "4" => Some(0x1c),
            "]" | "5" => Some(0x1d),
            "^" | "6" => Some(0x1e),
            "_" | "-" | "7" => Some(0x1f),
            "?" | "/" | "8" => Some(0x7f),
            _ if lower.len() == 1 => {
                let byte = lower.as_bytes()[0];
                byte.is_ascii_lowercase().then_some(byte - b'a' + 1)
            }
            _ => None,
        };
        if let Some(byte) = control {
            return Some(vec![byte]);
        }
    }

    let arrow_prefix: &[u8] = if application_cursor {
        b"\x1bO"
    } else {
        b"\x1b["
    };
    match lower.as_str() {
        "enter" => return Some(vec![b'\r']),
        "backspace" => return Some(vec![0x7f]),
        "tab" if modifiers.shift => return Some(b"\x1b[Z".to_vec()),
        "tab" => return Some(vec![b'\t']),
        "escape" => return Some(vec![0x1b]),
        "delete" => return Some(b"\x1b[3~".to_vec()),
        "insert" => return Some(b"\x1b[2~".to_vec()),
        "up" => return Some([arrow_prefix, b"A"].concat()),
        "down" => return Some([arrow_prefix, b"B"].concat()),
        "right" => return Some([arrow_prefix, b"C"].concat()),
        "left" => return Some([arrow_prefix, b"D"].concat()),
        "home" => return Some(b"\x1b[H".to_vec()),
        "end" => return Some(b"\x1b[F".to_vec()),
        "pageup" => return Some(b"\x1b[5~".to_vec()),
        "pagedown" => return Some(b"\x1b[6~".to_vec()),
        "f1" => return Some(b"\x1bOP".to_vec()),
        "f2" => return Some(b"\x1bOQ".to_vec()),
        "f3" => return Some(b"\x1bOR".to_vec()),
        "f4" => return Some(b"\x1bOS".to_vec()),
        "f5" => return Some(b"\x1b[15~".to_vec()),
        "f6" => return Some(b"\x1b[17~".to_vec()),
        "f7" => return Some(b"\x1b[18~".to_vec()),
        "f8" => return Some(b"\x1b[19~".to_vec()),
        "f9" => return Some(b"\x1b[20~".to_vec()),
        "f10" => return Some(b"\x1b[21~".to_vec()),
        "f11" => return Some(b"\x1b[23~".to_vec()),
        "f12" => return Some(b"\x1b[24~".to_vec()),
        _ => {}
    }

    if let Some(text) = keystroke.key_char.as_deref()
        && !text.is_empty()
    {
        if modifiers.control {
            return None;
        }
        if modifiers.alt && text == key {
            let mut bytes = vec![0x1b];
            bytes.extend_from_slice(text.as_bytes());
            return Some(bytes);
        }
        return Some(text.as_bytes().to_vec());
    }
    None
}

fn terminal_point_in_bounds(
    bounds: Bounds<Pixels>,
    position: Point<Pixels>,
    snapshot: &TerminalSnapshot,
    cell_width: f32,
    row_height: f32,
) -> Option<(usize, usize)> {
    let columns = usize::from(snapshot.size.cols);
    let rows = usize::from(snapshot.size.rows);
    if columns == 0 || rows == 0 || cell_width <= 0. || bounds.size.width <= px(0.) {
        return None;
    }
    let x = (position.x - bounds.origin.x).as_f32();
    let y = (position.y - bounds.origin.y).as_f32();
    if x < 0. || y < 0. || x >= bounds.size.width.as_f32() || y >= bounds.size.height.as_f32() {
        return None;
    }
    let row = ((y / row_height).floor() as usize).min(rows - 1);
    let column = ((x / cell_width).floor() as usize).min(columns - 1);
    Some((row, column))
}

fn terminal_selection_overlays(
    selection: TerminalSelection,
    snapshot: &TerminalSnapshot,
    cell_width: f32,
    row_height: f32,
) -> Vec<AnyElement> {
    let rows = usize::from(snapshot.size.rows);
    let columns = usize::from(snapshot.size.cols);
    if rows == 0 || columns == 0 {
        return Vec::new();
    }
    let (start, end) = selection.ordered();
    let start_row = start.0.min(rows - 1);
    let end_row = end.0.min(rows - 1);
    (start_row..=end_row)
        .map(|row| {
            let first = if row == start_row {
                start.1.min(columns - 1)
            } else {
                0
            };
            let last = if row == end_row {
                end.1.min(columns - 1)
            } else {
                columns - 1
            };
            let width = (last.saturating_sub(first) + 1) as f32 * cell_width;
            div()
                .absolute()
                .left(px(first as f32 * cell_width))
                .top(px(row as f32 * row_height))
                .w(px(width))
                .h(px(row_height - 1.))
                .rounded(px(2.))
                .bg(theme::accent().opacity(0.18))
                .into_any_element()
        })
        .collect()
}

fn terminal_search_overlays(
    matches: &[TerminalSearchMatch],
    active: Option<usize>,
    snapshot: &TerminalSnapshot,
    cell_width: f32,
    row_height: f32,
) -> Vec<AnyElement> {
    let rows = i32::from(snapshot.size.rows);
    let columns = usize::from(snapshot.size.cols);
    let display_offset = i32::try_from(snapshot.display_offset).unwrap_or(i32::MAX);
    matches
        .iter()
        .enumerate()
        .filter_map(|(index, search_match)| {
            let row = search_match.line.checked_add(display_offset)?;
            if row < 0 || row >= rows || search_match.column >= columns {
                return None;
            }
            let width = search_match.width.min(columns - search_match.column);
            let tone = if active == Some(index) {
                theme::warning()
            } else {
                theme::accent()
            };
            Some(
                div()
                    .absolute()
                    .left(px(search_match.column as f32 * cell_width))
                    .top(px(row as f32 * row_height))
                    .w(px(width as f32 * cell_width))
                    .h(px(row_height - 1.))
                    .rounded(px(2.))
                    .bg(tone.opacity(if active == Some(index) { 0.35 } else { 0.20 }))
                    .into_any_element(),
            )
        })
        .collect()
}

pub(super) fn terminal_lines(
    snapshot: &TerminalSnapshot,
    mono: &SharedString,
    font_size: f32,
    row_height: f32,
) -> Vec<AnyElement> {
    let rows = usize::from(snapshot.size.rows);
    let cols = usize::from(snapshot.size.cols);
    let cell_width = mono_cell_width(mono.as_ref(), font_size);
    let mut lines = Vec::with_capacity(rows);
    for row in 0..rows {
        let mut children: Vec<AnyElement> = Vec::new();

        // Background spans (explicit ANSI background or reverse video). They
        // cover spaces too, which is what vim/htop/tmux status lines need.
        let mut column = 0usize;
        while column < cols {
            let Some(cell) = snapshot.cell(row, column) else {
                break;
            };
            let Some(background) = terminal_cell_background(cell) else {
                column += 1;
                continue;
            };
            let start = column;
            while column < cols {
                let Some(next) = snapshot.cell(row, column) else {
                    break;
                };
                if terminal_cell_background(next) != Some(background) {
                    break;
                }
                column += 1;
            }
            children.push(
                div()
                    .absolute()
                    .left(px(start as f32 * cell_width))
                    .top(px(0.))
                    .w(px((column - start) as f32 * cell_width))
                    .h(px(row_height))
                    .bg(background)
                    .into_any_element(),
            );
        }

        // Foreground text runs. GPUI collapses whitespace, so everything is
        // positioned by terminal column instead of flex flow.
        let mut column = 0usize;
        while column < cols {
            let Some(cell) = snapshot.cell(row, column) else {
                break;
            };
            if normalized_cell_char(cell) == ' '
                || cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                || cell.flags.contains(CellFlags::HIDDEN)
            {
                column += 1;
                continue;
            }
            let style = terminal_cell_style(cell);
            let start = column;
            let mut text = String::new();
            while column < cols {
                let Some(next) = snapshot.cell(row, column) else {
                    break;
                };
                let character = normalized_cell_char(next);
                if character == ' ' || terminal_cell_style(next) != style {
                    break;
                }
                if !next.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    && !next.flags.contains(CellFlags::HIDDEN)
                {
                    text.push(character);
                    text.extend(next.zerowidth.iter());
                }
                column += 1;
            }
            let mut run = div()
                .absolute()
                .left(px(start as f32 * cell_width))
                .top(px(0.))
                .h(px(row_height))
                .flex()
                .items_center()
                .font_family(mono.clone())
                .text_size(px(font_size))
                .text_color(style.foreground)
                .whitespace_nowrap();
            if style.bold {
                run = run.font_weight(FontWeight(700.));
            }
            if style.italic {
                run = run.italic();
            }
            if style.underline {
                run = run.underline();
            }
            children.push(run.child(text).into_any_element());
        }
        lines.push(
            div()
                .relative()
                .w_full()
                .h(px(row_height))
                .flex_shrink_0()
                .children(children)
                .into_any_element(),
        );
    }
    lines
}

#[derive(Clone, Copy, PartialEq)]
struct TerminalCellStyle {
    foreground: Hsla,
    bold: bool,
    italic: bool,
    underline: bool,
}

fn terminal_cell_style(cell: &orbit_terminal::TerminalCell) -> TerminalCellStyle {
    let inverse = cell.flags.contains(CellFlags::INVERSE);
    let mut foreground = if inverse {
        terminal_cell_background_color(cell.background).unwrap_or(theme::terminal_bg())
    } else {
        terminal_color(cell.foreground)
    };
    if !inverse && cell.flags.contains(CellFlags::DIM) {
        foreground = foreground.opacity(0.7);
    }
    TerminalCellStyle {
        foreground,
        bold: cell
            .flags
            .intersects(CellFlags::BOLD | CellFlags::BOLD_ITALIC),
        italic: cell
            .flags
            .intersects(CellFlags::ITALIC | CellFlags::BOLD_ITALIC),
        underline: cell.flags.intersects(CellFlags::ALL_UNDERLINES),
    }
}

fn terminal_cell_background(cell: &orbit_terminal::TerminalCell) -> Option<Hsla> {
    if cell.flags.contains(CellFlags::INVERSE) {
        Some(terminal_color(cell.foreground))
    } else {
        terminal_cell_background_color(cell.background)
    }
}

fn terminal_cell_background_color(color: TerminalColor) -> Option<Hsla> {
    match color {
        TerminalColor::Named(TerminalNamedColor::Background) => None,
        other => Some(terminal_color(other)),
    }
}

pub(super) fn normalized_cell_char(cell: &orbit_terminal::TerminalCell) -> char {
    if cell.character == '\0' {
        ' '
    } else {
        cell.character
    }
}

pub(super) fn mono_cell_width(family: &str, font_size: f32) -> f32 {
    let ratio = if family.contains("Menlo") || family.contains("DejaVu") {
        0.602
    } else if family.contains("Consolas") {
        0.55
    } else {
        0.60
    };
    font_size * ratio
}

pub(super) fn terminal_color(color: TerminalColor) -> Hsla {
    match color {
        TerminalColor::Named(named) => match named {
            TerminalNamedColor::Black => theme::hex(0x1B2434FF),
            TerminalNamedColor::Red => theme::danger(),
            TerminalNamedColor::Green => theme::hex(0x62E29FFF),
            TerminalNamedColor::Yellow => theme::warning(),
            TerminalNamedColor::Blue => theme::hex(0x6CA8FFFF),
            TerminalNamedColor::Magenta => theme::hex(0xC39BFFFF),
            TerminalNamedColor::Cyan => theme::accent(),
            TerminalNamedColor::White => theme::text_body(),
            TerminalNamedColor::BrightBlack => theme::text_faint(),
            TerminalNamedColor::BrightRed => theme::hex(0xFF9AAFFF),
            TerminalNamedColor::BrightGreen => theme::hex(0x8CF3BEFF),
            TerminalNamedColor::BrightYellow => theme::hex(0xFFD983FF),
            TerminalNamedColor::BrightBlue => theme::hex(0x96C1FFFF),
            TerminalNamedColor::BrightMagenta => theme::hex(0xD8BCFFFF),
            TerminalNamedColor::BrightCyan => theme::accent_bright(),
            TerminalNamedColor::BrightWhite => theme::text_strong(),
            _ => theme::text_body(),
        },
        TerminalColor::Spec(rgb) => theme::hex(
            (u32::from(rgb.r) << 24) | (u32::from(rgb.g) << 16) | (u32::from(rgb.b) << 8) | 0xFF,
        ),
        TerminalColor::Indexed(index) => indexed_color(index),
    }
}

pub(super) fn indexed_color(index: u8) -> Hsla {
    const ANSI: [u32; 16] = [
        0x1B2434FF, 0xFF7189FF, 0x62E29FFF, 0xF4C35AFF, 0x6CA8FFFF, 0xC39BFFFF, 0x4FD8E8FF,
        0xD3E0F0FF, 0x5C708DFF, 0xFF9AAFFF, 0x8CF3BEFF, 0xFFD983FF, 0x96C1FFFF, 0xD8BCFFFF,
        0x86EEF7FF, 0xF2F7FDFF,
    ];
    match index {
        0..=15 => theme::hex(ANSI[usize::from(index)]),
        16..=231 => {
            let value = index - 16;
            let red = value / 36;
            let green = (value % 36) / 6;
            let blue = value % 6;
            let level = |channel: u8| {
                if channel == 0 { 0 } else { 55 + channel * 40 }
            };
            theme::hex(
                (u32::from(level(red)) << 24)
                    | (u32::from(level(green)) << 16)
                    | (u32::from(level(blue)) << 8)
                    | 0xFF,
            )
        }
        _ => {
            let gray = 8 + (index - 232) * 10;
            theme::hex(
                (u32::from(gray) << 24) | (u32::from(gray) << 16) | (u32::from(gray) << 8) | 0xFF,
            )
        }
    }
}

pub(super) fn offline_terminal_gate() -> AnyElement {
    gate_panel_tinted(
        IconName::Lock,
        theme::danger(),
        "终端已锁定",
        "当前节点处于离线状态，无法建立 SSH 会话。可返回机群总览恢复节点在线。",
    )
}
