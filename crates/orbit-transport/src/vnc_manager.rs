use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::connector::DirectTcpIpConnector;
use crate::vnc::{
    VncConfig, VncCursor, VncCutText, VncError, VncFrameBuffer, VncServerInfo, VncSession,
    VncUpdateStats,
};

pub const MAX_VNC_RECONNECT_ATTEMPTS: u32 = 20;
const DEFAULT_RECONNECT_ATTEMPTS: u32 = 3;
const COMMAND_BUFFER: usize = 128;

const KEYSYM_SHIFT_LEFT: u32 = 0xffe1;
const KEYSYM_SHIFT_RIGHT: u32 = 0xffe2;
const KEYSYM_CONTROL_LEFT: u32 = 0xffe3;
const KEYSYM_CONTROL_RIGHT: u32 = 0xffe4;
const KEYSYM_ALT_LEFT: u32 = 0xffe9;
const KEYSYM_ALT_RIGHT: u32 = 0xffea;
const KEYSYM_META_LEFT: u32 = 0xffeb;
const KEYSYM_META_RIGHT: u32 = 0xffec;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VncModifiers(u8);

impl VncModifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1 << 0);
    pub const CONTROL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);
    pub const META: Self = Self(1 << 3);

    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & 0x0f)
    }

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn contains(self, modifier: Self) -> bool {
        self.0 & modifier.0 == modifier.0
    }

    pub const fn pointer_mask_bits(self) -> u16 {
        (self.0 as u16) << 8
    }

    const fn insert(&mut self, modifier: Self) {
        self.0 |= modifier.0;
    }

    const fn remove(&mut self, modifier: Self) {
        self.0 &= !modifier.0;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VncPointerEvent {
    pub x: u16,
    pub y: u16,
    pub button_mask: u8,
    pub modifiers: VncModifiers,
}

impl VncPointerEvent {
    pub const fn protocol_mask(self) -> u8 {
        self.button_mask & 0x7f
    }

    pub const fn combined_mask(self) -> u16 {
        self.protocol_mask() as u16 | self.modifiers.pointer_mask_bits()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VncDesktopState {
    Connecting,
    Connected,
    Reconnecting { attempt: u32 },
    Disconnected,
    Failed { message: String },
    Closed,
}

impl VncDesktopState {
    pub const fn is_connected(&self) -> bool {
        matches!(self, Self::Connected)
    }
}

#[derive(Clone)]
pub struct VncDesktopSnapshot {
    pub revision: u64,
    pub state: VncDesktopState,
    pub server_info: Option<VncServerInfo>,
    pub framebuffer: Option<Arc<VncFrameBuffer>>,
    pub frame_size: Option<(u16, u16)>,
    pub frame_size_revision: u64,
    pub last_update: Option<VncUpdateStats>,
    pub pointer_x: u16,
    pub pointer_y: u16,
    pub pointer_buttons: u8,
    pub pointer_mask: u16,
    pub modifiers: VncModifiers,
    pub cut_text: Option<String>,
    pub cut_text_revision: u64,
    pub cursor: Option<Arc<VncCursor>>,
    pub cursor_revision: u64,
    pub bell_count: u64,
    pub reconnect_count: u32,
    pub full_update_requests: u64,
    pub incremental_update_requests: u64,
    pub error: Option<String>,
}

impl fmt::Debug for VncDesktopSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VncDesktopSnapshot")
            .field("revision", &self.revision)
            .field("state", &self.state)
            .field("frame_size", &self.frame_size)
            .field("frame_size_revision", &self.frame_size_revision)
            .field("last_update", &self.last_update)
            .field("pointer_mask", &self.pointer_mask)
            .field("modifiers", &self.modifiers)
            .field("has_cut_text", &self.cut_text.is_some())
            .field("cut_text_revision", &self.cut_text_revision)
            .field("has_cursor", &self.cursor.is_some())
            .field("cursor_revision", &self.cursor_revision)
            .field("bell_count", &self.bell_count)
            .field("reconnect_count", &self.reconnect_count)
            .field("full_update_requests", &self.full_update_requests)
            .field(
                "incremental_update_requests",
                &self.incremental_update_requests,
            )
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl VncDesktopSnapshot {
    fn initial() -> Self {
        Self {
            revision: 0,
            state: VncDesktopState::Connecting,
            server_info: None,
            framebuffer: None,
            frame_size: None,
            frame_size_revision: 0,
            last_update: None,
            pointer_x: 0,
            pointer_y: 0,
            pointer_buttons: 0,
            pointer_mask: 0,
            modifiers: VncModifiers::NONE,
            cut_text: None,
            cut_text_revision: 0,
            cursor: None,
            cursor_revision: 0,
            bell_count: 0,
            reconnect_count: 0,
            full_update_requests: 0,
            incremental_update_requests: 0,
            error: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VncDesktopCommand {
    Pointer(VncPointerEvent),
    Key { keysym: u32, down: bool },
    ClientCutText(VncCutText),
    Reconnect { max_attempts: Option<u32> },
    RequestFullUpdate,
    RequestIncrementalUpdate,
    Disconnect,
}

enum ActorCommand {
    Desktop(VncDesktopCommand),
    ClientCutText {
        text: VncCutText,
        completion: oneshot::Sender<Result<(), VncError>>,
    },
}

pub type VncConnectorFactory = Arc<dyn Fn() -> Arc<dyn DirectTcpIpConnector> + Send + Sync>;

#[derive(Clone)]
enum ConnectorSource {
    Direct,
    Shared(Arc<dyn DirectTcpIpConnector>),
    Factory(VncConnectorFactory),
}

impl fmt::Debug for ConnectorSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Direct => formatter.write_str("Direct"),
            Self::Shared(_) => formatter.write_str("Shared([REDACTED])"),
            Self::Factory(_) => formatter.write_str("Factory([REDACTED])"),
        }
    }
}

pub struct VncDesktopManager {
    config: VncConfig,
    connector: ConnectorSource,
    reconnect_attempts: u32,
    reconnect_delay: Duration,
}

impl fmt::Debug for VncDesktopManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VncDesktopManager")
            .field("config", &self.config)
            .field("connector", &self.connector)
            .field("reconnect_attempts", &self.reconnect_attempts)
            .field("reconnect_delay", &self.reconnect_delay)
            .finish()
    }
}

impl VncDesktopManager {
    pub fn new(config: VncConfig) -> Self {
        Self {
            config,
            connector: ConnectorSource::Direct,
            reconnect_attempts: DEFAULT_RECONNECT_ATTEMPTS,
            reconnect_delay: Duration::from_millis(500),
        }
    }

    pub fn with_connector(mut self, connector: Arc<dyn DirectTcpIpConnector>) -> Self {
        self.connector = ConnectorSource::Shared(connector);
        self
    }

    pub fn with_connector_factory(mut self, factory: VncConnectorFactory) -> Self {
        self.connector = ConnectorSource::Factory(factory);
        self
    }

    pub fn with_reconnect_policy(mut self, max_attempts: u32, delay: Duration) -> Self {
        self.reconnect_attempts = max_attempts.clamp(1, MAX_VNC_RECONNECT_ATTEMPTS);
        self.reconnect_delay = delay;
        self
    }

    pub fn start(self) -> Result<VncDesktopSession, VncError> {
        self.start_with_cancel(CancellationToken::new())
    }

    pub fn start_with_cancel(
        self,
        external_cancel: CancellationToken,
    ) -> Result<VncDesktopSession, VncError> {
        self.config.validate()?;
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|error| VncError::Runtime(error.to_string()))?;
        let cancel = external_cancel.child_token();
        let initial = VncDesktopSnapshot::initial();
        let (snapshot_tx, snapshot_rx) = watch::channel(initial.clone());
        let (command_tx, command_rx) = mpsc::channel(COMMAND_BUFFER);
        let actor = VncDesktopActor {
            config: self.config,
            connector: self.connector,
            reconnect_attempts: self.reconnect_attempts,
            reconnect_delay: self.reconnect_delay,
            snapshot: initial,
            snapshot_tx,
            commands: command_rx,
            cancel: cancel.clone(),
            session: None,
            active_connector: None,
            active_connector_owned: false,
            last_cut_text_events: 0,
            last_bell_count: 0,
            last_cursor_events: 0,
        };
        let task = runtime.spawn(actor.run());
        Ok(VncDesktopSession {
            snapshot_rx,
            command_tx,
            cancel,
            task: Some(task),
        })
    }
}

pub struct VncDesktopSession {
    snapshot_rx: watch::Receiver<VncDesktopSnapshot>,
    command_tx: mpsc::Sender<ActorCommand>,
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl fmt::Debug for VncDesktopSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VncDesktopSession")
            .field("snapshot", &self.snapshot())
            .field("cancelled", &self.cancel.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl VncDesktopSession {
    pub fn snapshot(&self) -> VncDesktopSnapshot {
        self.snapshot_rx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<VncDesktopSnapshot> {
        self.snapshot_rx.clone()
    }

    pub async fn send(&self, command: VncDesktopCommand) -> Result<(), VncError> {
        match command {
            VncDesktopCommand::ClientCutText(text) => self.send_clipboard_encoded(text).await,
            command => self
                .command_tx
                .send(ActorCommand::Desktop(command))
                .await
                .map_err(|_| VncError::Closed),
        }
    }

    pub async fn pointer(&self, event: VncPointerEvent) -> Result<(), VncError> {
        self.send(VncDesktopCommand::Pointer(event)).await
    }

    pub async fn key(&self, keysym: u32, down: bool) -> Result<(), VncError> {
        self.send(VncDesktopCommand::Key { keysym, down }).await
    }

    pub async fn send_clipboard(&self, text: &str) -> Result<(), VncError> {
        let text = VncCutText::encode(text)?;
        self.send_clipboard_encoded(text).await
    }

    pub async fn send_clipboard_encoded(&self, text: VncCutText) -> Result<(), VncError> {
        if text.is_empty() {
            return Err(VncError::EmptyClipboard);
        }
        if !self.snapshot().state.is_connected() {
            return Err(VncError::NotConnected);
        }
        let (completion, result) = oneshot::channel();
        self.command_tx
            .send(ActorCommand::ClientCutText { text, completion })
            .await
            .map_err(|_| VncError::Closed)?;
        result.await.map_err(|_| VncError::Closed)?
    }

    pub async fn request_full_update(&self) -> Result<(), VncError> {
        self.send(VncDesktopCommand::RequestFullUpdate).await
    }

    pub async fn request_incremental_update(&self) -> Result<(), VncError> {
        self.send(VncDesktopCommand::RequestIncrementalUpdate).await
    }

    pub async fn reconnect(&self, max_attempts: Option<u32>) -> Result<(), VncError> {
        self.send(VncDesktopCommand::Reconnect { max_attempts })
            .await
    }

    pub async fn disconnect(&self) -> Result<(), VncError> {
        self.send(VncDesktopCommand::Disconnect).await
    }

    pub async fn close(&mut self) -> Result<(), VncError> {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            task.await
                .map_err(|error| VncError::Runtime(error.to_string()))?;
        }
        Ok(())
    }
}

impl Drop for VncDesktopSession {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct OpenedConnection {
    session: VncSession,
    connector: Option<Arc<dyn DirectTcpIpConnector>>,
    connector_owned: bool,
}

struct VncDesktopActor {
    config: VncConfig,
    connector: ConnectorSource,
    reconnect_attempts: u32,
    reconnect_delay: Duration,
    snapshot: VncDesktopSnapshot,
    snapshot_tx: watch::Sender<VncDesktopSnapshot>,
    commands: mpsc::Receiver<ActorCommand>,
    cancel: CancellationToken,
    session: Option<VncSession>,
    active_connector: Option<Arc<dyn DirectTcpIpConnector>>,
    active_connector_owned: bool,
    last_cut_text_events: u64,
    last_bell_count: u64,
    last_cursor_events: u64,
}

enum ConnectedEvent {
    Shutdown,
    Command(Option<ActorCommand>),
    Update(Result<VncUpdateStats, VncError>),
}

enum ConnectedExit {
    Shutdown,
    Disconnected { error: Option<String> },
    Reconnect { max_attempts: Option<u32> },
}

enum WaitExit {
    Shutdown,
    Disconnect,
    Reconnect { max_attempts: Option<u32> },
}

impl VncDesktopActor {
    async fn run(mut self) {
        let initial = self.connect_once(self.cancel.child_token()).await;
        if self.cancel.is_cancelled() {
            self.finish_closed().await;
            return;
        }
        match initial {
            Ok(opened) => {
                self.install(opened);
                self.publish_connected();
            }
            Err(error) => self.publish_failed(&error),
        }

        loop {
            if self.cancel.is_cancelled() {
                self.finish_closed().await;
                return;
            }
            if let Some(mut session) = self.session.take() {
                match self.run_connected_session(&mut session).await {
                    ConnectedExit::Shutdown => {
                        let _ = session.close().await;
                        self.release_connector(true).await;
                        self.finish_closed().await;
                        return;
                    }
                    ConnectedExit::Disconnected { error } => {
                        let _ = session.close().await;
                        self.release_connector(false).await;
                        self.publish_disconnected(error);
                    }
                    ConnectedExit::Reconnect { max_attempts } => {
                        let _ = session.close().await;
                        self.release_connector(false).await;
                        self.reconnect(max_attempts).await;
                    }
                }
            } else {
                match self.wait_for_command().await {
                    WaitExit::Shutdown => {
                        self.finish_closed().await;
                        return;
                    }
                    WaitExit::Disconnect => self.publish_disconnected(None),
                    WaitExit::Reconnect { max_attempts } => {
                        self.reconnect(max_attempts).await;
                    }
                }
            }
        }
    }

    async fn connect_once(
        &mut self,
        cancel: CancellationToken,
    ) -> Result<OpenedConnection, VncError> {
        match self.connector.clone() {
            ConnectorSource::Direct => {
                VncSession::connect(self.config.clone(), cancel)
                    .await
                    .map(|session| OpenedConnection {
                        session,
                        connector: None,
                        connector_owned: false,
                    })
            }
            ConnectorSource::Shared(shared) => {
                self.connect_via_connector(shared, false, cancel).await
            }
            ConnectorSource::Factory(factory) => {
                self.connect_via_connector(factory(), true, cancel).await
            }
        }
    }

    async fn connect_via_connector(
        &mut self,
        connector: Arc<dyn DirectTcpIpConnector>,
        connector_owned: bool,
        cancel: CancellationToken,
    ) -> Result<OpenedConnection, VncError> {
        let target = self.config.target()?;
        let stream =
            match VncSession::open_tunnel_stream(&connector, &target, &self.config, cancel.clone())
                .await
            {
                Ok(stream) => stream,
                Err(error) => {
                    if connector_owned {
                        close_connector_once(&connector).await;
                    }
                    return Err(error);
                }
            };
        match VncSession::connect_tunnel_stream(stream, &self.config, cancel).await {
            Ok(session) => Ok(OpenedConnection {
                session,
                connector: Some(connector),
                connector_owned,
            }),
            Err(error) => {
                if connector_owned {
                    close_connector_once(&connector).await;
                }
                Err(error)
            }
        }
    }

    fn install(&mut self, opened: OpenedConnection) {
        self.session = Some(opened.session);
        self.active_connector = opened.connector;
        self.active_connector_owned = opened.connector_owned;
    }

    async fn release_connector(&mut self, close_shared: bool) {
        if let Some(connector) = self.active_connector.take()
            && (self.active_connector_owned || close_shared)
        {
            close_connector_once(&connector).await;
        }
        self.active_connector_owned = false;
    }

    async fn finish_closed(&mut self) {
        if let Some(mut session) = self.session.take() {
            let _ = session.close().await;
        }
        self.release_connector(true).await;
        if let ConnectorSource::Shared(connector) = &self.connector {
            close_connector_once(connector).await;
        }
        self.reset_pointer_state();
        self.publish(VncDesktopState::Closed, None);
    }

    fn publish_connected(&mut self) {
        let Some((info, framebuffer, cut_events, bell_count, cursor_events, cursor)) =
            self.session.as_ref().map(|session| {
                (
                    session.server_info().clone(),
                    session.framebuffer().clone(),
                    session.cut_text_events(),
                    session.bell_count(),
                    session.cursor_events(),
                    session.cursor().cloned(),
                )
            })
        else {
            return;
        };
        self.update_frame_size(info.width, info.height);
        self.snapshot.server_info = Some(info);
        self.snapshot.framebuffer = Some(Arc::new(framebuffer));
        self.snapshot.last_update = None;
        self.snapshot.full_update_requests = self.snapshot.full_update_requests.saturating_add(1);
        self.last_cut_text_events = cut_events;
        self.last_bell_count = bell_count;
        self.last_cursor_events = cursor_events;
        if let Some(cursor) = cursor {
            self.snapshot.cursor = Some(Arc::new(cursor));
            self.snapshot.cursor_revision = self.snapshot.cursor_revision.saturating_add(1);
        } else if self.snapshot.cursor.is_some() {
            self.snapshot.cursor = None;
            self.snapshot.cursor_revision = self.snapshot.cursor_revision.saturating_add(1);
        }
        self.reset_pointer_state();
        self.publish(VncDesktopState::Connected, None);
    }

    fn publish_update(&mut self, session: &VncSession, stats: VncUpdateStats) {
        self.snapshot.server_info = Some(session.server_info().clone());
        self.snapshot.framebuffer = Some(Arc::new(session.framebuffer().clone()));
        self.update_frame_size(session.server_info().width, session.server_info().height);
        self.snapshot.last_update = Some(stats);
        let cut_events = session.cut_text_events();
        if cut_events != self.last_cut_text_events {
            self.snapshot.cut_text = session.last_cut_text().map(str::to_owned);
            self.snapshot.cut_text_revision = self
                .snapshot
                .cut_text_revision
                .saturating_add(cut_events.abs_diff(self.last_cut_text_events));
            self.last_cut_text_events = cut_events;
        }
        let bell_count = session.bell_count();
        if bell_count > self.last_bell_count {
            self.snapshot.bell_count = self
                .snapshot
                .bell_count
                .saturating_add(bell_count - self.last_bell_count);
            self.last_bell_count = bell_count;
        }
        let cursor_events = session.cursor_events();
        if cursor_events != self.last_cursor_events {
            self.snapshot.cursor = session.cursor().cloned().map(Arc::new);
            self.snapshot.cursor_revision = self
                .snapshot
                .cursor_revision
                .saturating_add(cursor_events.abs_diff(self.last_cursor_events));
            self.last_cursor_events = cursor_events;
        }
        self.bump_revision();
    }

    fn update_frame_size(&mut self, width: u16, height: u16) {
        let size = (width, height);
        if self.snapshot.frame_size != Some(size) {
            self.snapshot.frame_size = Some(size);
            self.snapshot.frame_size_revision = self.snapshot.frame_size_revision.saturating_add(1);
        }
    }

    fn publish_reconnecting(&mut self, attempt: u32, error: Option<String>) {
        self.snapshot.reconnect_count = self.snapshot.reconnect_count.saturating_add(1);
        self.reset_pointer_state();
        self.publish(VncDesktopState::Reconnecting { attempt }, error);
    }

    fn publish_failed(&mut self, error: &VncError) {
        let message = error.to_string();
        self.reset_pointer_state();
        self.publish(
            VncDesktopState::Failed {
                message: message.clone(),
            },
            Some(message),
        );
    }

    fn publish_disconnected(&mut self, error: Option<String>) {
        self.reset_pointer_state();
        self.publish(VncDesktopState::Disconnected, error);
    }

    fn reset_pointer_state(&mut self) {
        self.snapshot.pointer_buttons = 0;
        self.snapshot.pointer_mask = 0;
        self.snapshot.modifiers = VncModifiers::NONE;
    }

    fn publish(&mut self, state: VncDesktopState, error: Option<String>) {
        self.snapshot.state = state;
        self.snapshot.error = error;
        self.bump_revision();
    }

    fn bump_revision(&mut self) {
        self.snapshot.revision = self.snapshot.revision.saturating_add(1);
        self.snapshot_tx.send_replace(self.snapshot.clone());
    }

    async fn run_connected_session(&mut self, session: &mut VncSession) -> ConnectedExit {
        loop {
            let event = tokio::select! {
                _ = self.cancel.cancelled() => ConnectedEvent::Shutdown,
                command = self.commands.recv() => ConnectedEvent::Command(command),
                result = session.read_update(self.cancel.child_token()) => ConnectedEvent::Update(result),
            };
            match event {
                ConnectedEvent::Shutdown => return ConnectedExit::Shutdown,
                ConnectedEvent::Command(None) => return ConnectedExit::Shutdown,
                ConnectedEvent::Command(Some(ActorCommand::Desktop(
                    VncDesktopCommand::Disconnect,
                ))) => {
                    return ConnectedExit::Disconnected { error: None };
                }
                ConnectedEvent::Command(Some(ActorCommand::Desktop(
                    VncDesktopCommand::Reconnect { max_attempts },
                ))) => {
                    return ConnectedExit::Reconnect { max_attempts };
                }
                ConnectedEvent::Command(Some(command)) => {
                    let result = match command {
                        ActorCommand::Desktop(command) => {
                            self.handle_connected_command(session, command).await
                        }
                        ActorCommand::ClientCutText { text, completion } => {
                            let result = self
                                .handle_connected_command(
                                    session,
                                    VncDesktopCommand::ClientCutText(text),
                                )
                                .await;
                            let reply = match &result {
                                Ok(()) => Ok(()),
                                Err(error) => Err(clipboard_reply_error(error)),
                            };
                            let _ = completion.send(reply);
                            result
                        }
                    };
                    if let Err(error) = result {
                        if self.cancel.is_cancelled() {
                            return ConnectedExit::Shutdown;
                        }
                        return ConnectedExit::Disconnected {
                            error: Some(error.to_string()),
                        };
                    }
                }
                ConnectedEvent::Update(Err(error)) => {
                    if self.cancel.is_cancelled() {
                        return ConnectedExit::Shutdown;
                    }
                    return ConnectedExit::Disconnected {
                        error: Some(error.to_string()),
                    };
                }
                ConnectedEvent::Update(Ok(stats)) => {
                    let resized = stats.resized;
                    self.publish_update(session, stats);
                    if let Err(error) = session
                        .request_update(!resized, self.cancel.child_token())
                        .await
                    {
                        return ConnectedExit::Disconnected {
                            error: Some(error.to_string()),
                        };
                    }
                    if resized {
                        self.snapshot.full_update_requests =
                            self.snapshot.full_update_requests.saturating_add(1);
                    } else {
                        self.snapshot.incremental_update_requests =
                            self.snapshot.incremental_update_requests.saturating_add(1);
                    }
                    self.bump_revision();
                }
            }
        }
    }

    async fn handle_connected_command(
        &mut self,
        session: &mut VncSession,
        command: VncDesktopCommand,
    ) -> Result<(), VncError> {
        match command {
            VncDesktopCommand::Pointer(event) => {
                self.sync_modifiers(session, event.modifiers).await?;
                let button_mask = event.protocol_mask();
                session
                    .send_pointer(event.x, event.y, button_mask, self.cancel.child_token())
                    .await?;
                self.snapshot.pointer_x = event.x;
                self.snapshot.pointer_y = event.y;
                self.snapshot.pointer_buttons = button_mask;
                self.snapshot.modifiers = event.modifiers;
                self.snapshot.pointer_mask = event.combined_mask();
                self.bump_revision();
            }
            VncDesktopCommand::Key { keysym, down } => {
                session
                    .send_key(keysym, down, self.cancel.child_token())
                    .await?;
                if let Some(modifier) = modifier_for_keysym(keysym) {
                    if down {
                        self.snapshot.modifiers.insert(modifier);
                    } else {
                        self.snapshot.modifiers.remove(modifier);
                    }
                    self.snapshot.pointer_mask = self.snapshot.pointer_buttons as u16
                        | self.snapshot.modifiers.pointer_mask_bits();
                    self.bump_revision();
                }
            }
            VncDesktopCommand::ClientCutText(text) => {
                session
                    .send_cut_text(&text, self.cancel.child_token())
                    .await?;
            }
            VncDesktopCommand::RequestFullUpdate => {
                session
                    .request_update(false, self.cancel.child_token())
                    .await?;
                self.snapshot.full_update_requests =
                    self.snapshot.full_update_requests.saturating_add(1);
                self.bump_revision();
            }
            VncDesktopCommand::RequestIncrementalUpdate => {
                session
                    .request_update(true, self.cancel.child_token())
                    .await?;
                self.snapshot.incremental_update_requests =
                    self.snapshot.incremental_update_requests.saturating_add(1);
                self.bump_revision();
            }
            VncDesktopCommand::Disconnect | VncDesktopCommand::Reconnect { .. } => {}
        }
        Ok(())
    }

    async fn sync_modifiers(
        &mut self,
        session: &mut VncSession,
        desired: VncModifiers,
    ) -> Result<(), VncError> {
        let current = self.snapshot.modifiers;
        for (modifier, keysym) in modifier_keysyms() {
            let wanted = desired.contains(modifier);
            let active = current.contains(modifier);
            if wanted && !active {
                session
                    .send_key(keysym, true, self.cancel.child_token())
                    .await?;
            } else if !wanted && active {
                session
                    .send_key(keysym, false, self.cancel.child_token())
                    .await?;
            }
        }
        Ok(())
    }

    async fn reconnect(&mut self, max_attempts: Option<u32>) {
        let attempts = max_attempts
            .unwrap_or(self.reconnect_attempts)
            .clamp(1, MAX_VNC_RECONNECT_ATTEMPTS);
        let mut last_error = None;
        for attempt in 1..=attempts {
            if self.cancel.is_cancelled() {
                return;
            }
            self.publish_reconnecting(attempt, last_error.clone());
            match self.connect_once(self.cancel.child_token()).await {
                Ok(opened) => {
                    self.install(opened);
                    self.publish_connected();
                    return;
                }
                Err(error) => {
                    if self.cancel.is_cancelled() {
                        return;
                    }
                    let message = error.to_string();
                    last_error = Some(message.clone());
                    if attempt < attempts {
                        self.publish(VncDesktopState::Reconnecting { attempt }, Some(message));
                        tokio::select! {
                            _ = self.cancel.cancelled() => return,
                            _ = tokio::time::sleep(self.reconnect_delay) => {}
                        }
                    }
                }
            }
        }
        if let Some(error) = last_error {
            self.reset_pointer_state();
            self.publish(
                VncDesktopState::Failed {
                    message: error.clone(),
                },
                Some(error),
            );
        }
    }

    async fn wait_for_command(&mut self) -> WaitExit {
        loop {
            let command = tokio::select! {
                _ = self.cancel.cancelled() => return WaitExit::Shutdown,
                command = self.commands.recv() => command,
            };
            match command {
                None => return WaitExit::Shutdown,
                Some(ActorCommand::Desktop(VncDesktopCommand::Disconnect)) => {
                    return WaitExit::Disconnect;
                }
                Some(ActorCommand::Desktop(VncDesktopCommand::Reconnect { max_attempts })) => {
                    return WaitExit::Reconnect { max_attempts };
                }
                Some(ActorCommand::ClientCutText { completion, .. }) => {
                    let _ = completion.send(Err(VncError::NotConnected));
                }
                Some(ActorCommand::Desktop(
                    VncDesktopCommand::Pointer(_)
                    | VncDesktopCommand::Key { .. }
                    | VncDesktopCommand::ClientCutText(_)
                    | VncDesktopCommand::RequestFullUpdate
                    | VncDesktopCommand::RequestIncrementalUpdate,
                )) => {}
            }
        }
    }
}

fn clipboard_reply_error(error: &VncError) -> VncError {
    match error {
        VncError::Closed => VncError::Closed,
        VncError::Cancelled => VncError::Cancelled,
        VncError::Timeout => VncError::Timeout,
        VncError::Io(error) => VncError::Io(std::io::Error::new(error.kind(), error.to_string())),
        other => VncError::Runtime(other.to_string()),
    }
}

async fn close_connector_once(connector: &Arc<dyn DirectTcpIpConnector>) {
    if !connector.is_closed().await {
        let _ = connector.close().await;
    }
}

fn modifier_for_keysym(keysym: u32) -> Option<VncModifiers> {
    Some(match keysym {
        KEYSYM_SHIFT_LEFT | KEYSYM_SHIFT_RIGHT => VncModifiers::SHIFT,
        KEYSYM_CONTROL_LEFT | KEYSYM_CONTROL_RIGHT => VncModifiers::CONTROL,
        KEYSYM_ALT_LEFT | KEYSYM_ALT_RIGHT => VncModifiers::ALT,
        KEYSYM_META_LEFT | KEYSYM_META_RIGHT => VncModifiers::META,
        _ => return None,
    })
}

fn modifier_keysyms() -> [(VncModifiers, u32); 4] {
    [
        (VncModifiers::SHIFT, KEYSYM_SHIFT_LEFT),
        (VncModifiers::CONTROL, KEYSYM_CONTROL_LEFT),
        (VncModifiers::ALT, KEYSYM_ALT_LEFT),
        (VncModifiers::META, KEYSYM_META_LEFT),
    ]
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use async_trait::async_trait;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex as AsyncMutex;

    use super::*;
    use crate::connector::TunnelStream;
    use crate::error::TransportError;
    use crate::target::TcpTarget;

    const RFB_VERSION: &[u8; 12] = b"RFB 003.008\n";
    const PIXEL_FORMAT: [u8; 16] = [32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0];

    async fn handshake_none<S>(stream: &mut S, width: u16, height: u16, name: &str)
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        stream.write_all(RFB_VERSION).await.expect("version");
        let mut client_version = [0_u8; 12];
        stream
            .read_exact(&mut client_version)
            .await
            .expect("client version");
        assert_eq!(&client_version, RFB_VERSION);
        stream.write_all(&[1, 1]).await.expect("security list");
        let mut selected = [0_u8; 1];
        stream.read_exact(&mut selected).await.expect("select");
        assert_eq!(selected[0], 1);
        stream
            .write_all(&0_u32.to_be_bytes())
            .await
            .expect("security result");
        let mut shared = [0_u8; 1];
        stream.read_exact(&mut shared).await.expect("shared");
        assert_eq!(shared[0], 1);
        let mut init = Vec::new();
        init.extend_from_slice(&width.to_be_bytes());
        init.extend_from_slice(&height.to_be_bytes());
        init.extend_from_slice(&PIXEL_FORMAT);
        init.extend_from_slice(&(name.len() as u32).to_be_bytes());
        init.extend_from_slice(name.as_bytes());
        stream.write_all(&init).await.expect("server init");
        let mut settings = [0_u8; 58];
        stream
            .read_exact(&mut settings)
            .await
            .expect("client settings");
        assert_eq!(&settings[48..50], &[3, 0]);
    }

    fn raw_update() -> Vec<u8> {
        let mut update = vec![0, 0, 0, 1];
        update.extend_from_slice(&0_u16.to_be_bytes());
        update.extend_from_slice(&0_u16.to_be_bytes());
        update.extend_from_slice(&2_u16.to_be_bytes());
        update.extend_from_slice(&1_u16.to_be_bytes());
        update.extend_from_slice(&0_i32.to_be_bytes());
        update.extend_from_slice(&[0, 0, 255, 0, 0, 255, 0, 0]);
        update
    }

    async fn read_fixed<S, const N: usize>(
        stream: &mut S,
        timeout: Duration,
    ) -> std::io::Result<[u8; N]>
    where
        S: AsyncRead + Unpin,
    {
        tokio::time::timeout(timeout, async {
            let mut bytes = [0_u8; N];
            stream.read_exact(&mut bytes).await?;
            Ok(bytes)
        })
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "read timeout"))?
    }

    async fn wait_snapshot(
        session: &VncDesktopSession,
        predicate: impl Fn(&VncDesktopSnapshot) -> bool,
    ) -> VncDesktopSnapshot {
        let mut receiver = session.subscribe();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let snapshot = receiver.borrow_and_update().clone();
            if predicate(&snapshot) {
                return snapshot;
            }
            tokio::time::timeout_at(deadline, receiver.changed())
                .await
                .expect("snapshot timeout")
                .expect("snapshot channel closed");
        }
    }

    #[tokio::test]
    async fn desktop_session_handles_frames_input_events_disconnect_and_reconnect() {
        let command_debug = format!(
            "{:?}",
            VncDesktopCommand::ClientCutText(
                VncCutText::encode("private-clipboard").expect("encoded clipboard")
            )
        );
        assert!(command_debug.contains("[REDACTED]"), "{command_debug}");
        assert!(
            !command_debug.contains("private-clipboard"),
            "{command_debug}"
        );

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept first");
            handshake_none(&mut stream, 2, 1, "desktop-1").await;
            stream.write_all(&[2]).await.expect("bell");
            let clipboard = b"clipboard caf\xe9";
            stream
                .write_all(&[3, 0, 0, 0])
                .await
                .expect("cut text header");
            stream
                .write_all(&(clipboard.len() as u32).to_be_bytes())
                .await
                .expect("cut text length");
            stream.write_all(clipboard).await.expect("cut text");
            stream.write_all(&raw_update()).await.expect("raw update");

            let request = read_fixed::<_, 10>(&mut stream, Duration::from_secs(2))
                .await
                .expect("auto incremental request");
            assert_eq!(request[0], 3);
            assert_eq!(request[1], 1);

            let key_down = read_fixed::<_, 8>(&mut stream, Duration::from_secs(2))
                .await
                .expect("ctrl down");
            assert_eq!(key_down[0], 4);
            assert_eq!(key_down[1], 1);
            assert_eq!(&key_down[4..8], &KEYSYM_CONTROL_LEFT.to_be_bytes());
            let pointer = read_fixed::<_, 6>(&mut stream, Duration::from_secs(2))
                .await
                .expect("pointer");
            assert_eq!(pointer, [5, 1, 0, 1, 0, 0]);

            let key_up = read_fixed::<_, 8>(&mut stream, Duration::from_secs(2))
                .await
                .expect("ctrl up");
            assert_eq!(key_up[0], 4);
            assert_eq!(key_up[1], 0);
            assert_eq!(&key_up[4..8], &KEYSYM_CONTROL_LEFT.to_be_bytes());
            let pointer_release = read_fixed::<_, 6>(&mut stream, Duration::from_secs(2))
                .await
                .expect("pointer release");
            assert_eq!(pointer_release, [5, 0, 0, 1, 0, 0]);

            let cut_text_header = read_fixed::<_, 8>(&mut stream, Duration::from_secs(2))
                .await
                .expect("client cut text header");
            assert_eq!(cut_text_header, [6, 0, 0, 0, 0, 0, 0, 5]);
            let cut_text = read_fixed::<_, 5>(&mut stream, Duration::from_secs(2))
                .await
                .expect("client cut text");
            assert_eq!(&cut_text, b"caf\xe9\n");

            let full_request = read_fixed::<_, 10>(&mut stream, Duration::from_secs(2))
                .await
                .expect("full update request");
            assert_eq!(full_request[0], 3);
            assert_eq!(full_request[1], 0);
            drop(stream);

            let (mut stream, _) = listener.accept().await.expect("accept reconnect");
            handshake_none(&mut stream, 1, 1, "desktop-2").await;
            let mut closed = [0_u8; 1];
            let read = tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut closed))
                .await
                .expect("disconnect timeout");
            assert!(read.is_err(), "second connection should close at EOF");
        });

        let config = VncConfig::new("127.0.0.1", port);
        let mut session = VncDesktopManager::new(config)
            .with_reconnect_policy(2, Duration::from_millis(10))
            .start()
            .expect("start");
        let snapshot = wait_snapshot(&session, |snapshot| {
            snapshot.last_update.is_some() && snapshot.cut_text.is_some()
        })
        .await;
        assert!(snapshot.state.is_connected());
        assert_eq!(snapshot.server_info.as_ref().unwrap().name, "desktop-1");
        assert_eq!(snapshot.frame_size, Some((2, 1)));
        assert_eq!(snapshot.frame_size_revision, 1);
        assert_eq!(snapshot.bell_count, 1);
        assert_eq!(snapshot.cut_text.as_deref(), Some("clipboard café"));
        assert_eq!(snapshot.cut_text_revision, 1);
        assert_eq!(snapshot.full_update_requests, 1);
        assert_eq!(snapshot.incremental_update_requests, 1);
        assert_eq!(
            snapshot.framebuffer.as_ref().unwrap().rgba(),
            &[255, 0, 0, 255, 0, 255, 0, 255]
        );

        let invalid = session
            .send_clipboard("private-✓")
            .await
            .expect_err("unsupported clipboard character");
        assert!(matches!(invalid, VncError::UnsupportedClipboardEncoding));
        assert!(!invalid.to_string().contains("private"));
        let empty = session
            .send_clipboard("")
            .await
            .expect_err("empty clipboard");
        assert!(matches!(empty, VncError::EmptyClipboard));

        session
            .pointer(VncPointerEvent {
                x: 1,
                y: 0,
                button_mask: 1,
                modifiers: VncModifiers::CONTROL,
            })
            .await
            .expect("pointer");
        let snapshot = wait_snapshot(&session, |snapshot| snapshot.pointer_mask == 0x0201).await;
        assert_eq!(snapshot.modifiers, VncModifiers::CONTROL);
        assert_eq!(snapshot.pointer_buttons, 1);

        session
            .key(KEYSYM_CONTROL_LEFT, false)
            .await
            .expect("ctrl up");
        let snapshot = wait_snapshot(&session, |snapshot| {
            snapshot.modifiers == VncModifiers::NONE && snapshot.pointer_mask == 1
        })
        .await;
        assert_eq!(snapshot.pointer_buttons, 1);

        session
            .pointer(VncPointerEvent {
                x: 1,
                y: 0,
                button_mask: 0,
                modifiers: VncModifiers::NONE,
            })
            .await
            .expect("release");
        let snapshot = wait_snapshot(&session, |snapshot| snapshot.pointer_mask == 0).await;
        assert_eq!(snapshot.pointer_buttons, 0);

        session
            .send_clipboard("café\n")
            .await
            .expect("send clipboard");
        session.request_full_update().await.expect("full update");
        wait_snapshot(&session, |snapshot| snapshot.full_update_requests == 2).await;
        let disconnected = wait_snapshot(&session, |snapshot| {
            snapshot.state == VncDesktopState::Disconnected && snapshot.error.is_some()
        })
        .await;
        assert!(disconnected.framebuffer.is_some());
        assert_eq!(disconnected.frame_size, Some((2, 1)));
        assert_eq!(disconnected.pointer_mask, 0);
        assert_eq!(disconnected.reconnect_count, 0);
        let not_connected = session
            .send_clipboard("late")
            .await
            .expect_err("disconnected clipboard");
        assert!(matches!(not_connected, VncError::NotConnected));

        session.reconnect(Some(2)).await.expect("reconnect command");
        let reconnected = wait_snapshot(&session, |snapshot| {
            snapshot.state.is_connected()
                && snapshot
                    .server_info
                    .as_ref()
                    .is_some_and(|info| info.name == "desktop-2")
        })
        .await;
        assert_eq!(reconnected.reconnect_count, 1);
        assert_eq!(reconnected.frame_size, Some((1, 1)));
        assert_eq!(reconnected.frame_size_revision, 2);
        assert_eq!(reconnected.full_update_requests, 3);

        session.disconnect().await.expect("disconnect command");
        let queued_after_disconnect = session
            .send(VncDesktopCommand::ClientCutText(
                VncCutText::encode("late").expect("encoded clipboard"),
            ))
            .await
            .expect_err("clipboard queued after disconnect");
        assert!(matches!(queued_after_disconnect, VncError::NotConnected));
        let disconnected = wait_snapshot(&session, |snapshot| {
            snapshot.state == VncDesktopState::Disconnected && snapshot.error.is_none()
        })
        .await;
        assert_eq!(disconnected.pointer_mask, 0);

        session.close().await.expect("close");
        assert_eq!(session.snapshot().state, VncDesktopState::Closed);
        tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .expect("server timeout")
            .expect("server task");
    }

    struct MockConnector {
        expected_target: TcpTarget,
        stream: AsyncMutex<Option<Box<dyn TunnelStream>>>,
        close_calls: AtomicUsize,
        closed: AtomicBool,
    }

    impl MockConnector {
        fn with_stream(target: TcpTarget, stream: impl TunnelStream + 'static) -> Arc<Self> {
            Arc::new(Self {
                expected_target: target,
                stream: AsyncMutex::new(Some(Box::new(stream))),
                close_calls: AtomicUsize::new(0),
                closed: AtomicBool::new(false),
            })
        }
    }

    #[async_trait]
    impl DirectTcpIpConnector for MockConnector {
        async fn open_tcpip(
            &self,
            target: &TcpTarget,
            _cancel: CancellationToken,
        ) -> Result<Box<dyn TunnelStream>, TransportError> {
            assert_eq!(target, &self.expected_target);
            self.stream
                .lock()
                .await
                .take()
                .ok_or(TransportError::Closed)
        }

        async fn is_closed(&self) -> bool {
            self.closed.load(Ordering::SeqCst)
        }

        async fn close(&self) -> Result<(), TransportError> {
            self.close_calls.fetch_add(1, Ordering::SeqCst);
            self.closed.store(true, Ordering::SeqCst);
            self.stream.lock().await.take();
            Ok(())
        }
    }

    #[tokio::test]
    async fn desktop_manager_connects_and_closes_through_optional_connector() {
        let target = TcpTarget::new("vnc.internal", 5900).expect("target");
        let (client_stream, mut server_stream) = tokio::io::duplex(64 * 1024);
        let connector = MockConnector::with_stream(target, client_stream);
        let server = tokio::spawn(async move {
            handshake_none(&mut server_stream, 1, 1, "connector-vnc").await;
            let mut closed = [0_u8; 1];
            let read = tokio::time::timeout(
                Duration::from_secs(3),
                server_stream.read_exact(&mut closed),
            )
            .await
            .expect("close timeout");
            assert!(read.is_err());
        });
        let mut session = VncDesktopManager::new(VncConfig::new("vnc.internal", 5900))
            .with_connector(connector.clone())
            .start()
            .expect("start");
        let snapshot = wait_snapshot(&session, VncDesktopSnapshot::is_connected_state).await;
        assert_eq!(snapshot.server_info.as_ref().unwrap().name, "connector-vnc");
        assert_eq!(connector.close_calls.load(Ordering::SeqCst), 0);
        session.close().await.expect("close");
        assert_eq!(connector.close_calls.load(Ordering::SeqCst), 1);
        assert!(connector.is_closed().await);
        assert_eq!(session.snapshot().state, VncDesktopState::Closed);
        tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .expect("server timeout")
            .expect("server task");
    }

    #[tokio::test]
    async fn reconnect_attempts_are_limited_and_cancellable() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("listen");
        let port = listener.local_addr().expect("addr").port();
        let mut config = VncConfig::new("127.0.0.1", port);
        config.connect_timeout = Duration::from_millis(100);
        config.io_timeout = Duration::from_millis(30);
        let mut session = VncDesktopManager::new(config.clone())
            .with_reconnect_policy(2, Duration::from_millis(10))
            .start()
            .expect("start");
        wait_snapshot(&session, |snapshot| {
            matches!(snapshot.state, VncDesktopState::Failed { .. })
        })
        .await;
        session.reconnect(Some(2)).await.expect("reconnect command");
        let failed = wait_snapshot(&session, |snapshot| {
            matches!(snapshot.state, VncDesktopState::Failed { .. })
                && snapshot.reconnect_count == 2
        })
        .await;
        assert!(failed.error.is_some());
        session.close().await.expect("close");

        config.io_timeout = Duration::from_millis(30);
        let mut cancelling = VncDesktopManager::new(config)
            .with_reconnect_policy(5, Duration::from_millis(200))
            .start()
            .expect("start");
        wait_snapshot(&cancelling, |snapshot| {
            matches!(snapshot.state, VncDesktopState::Failed { .. })
        })
        .await;
        cancelling.reconnect(Some(5)).await.expect("reconnect");
        let reconnecting = wait_snapshot(&cancelling, |snapshot| {
            matches!(snapshot.state, VncDesktopState::Reconnecting { attempt: 1 })
                && snapshot.error.is_some()
        })
        .await;
        assert_eq!(reconnecting.reconnect_count, 1);
        let started = tokio::time::Instant::now();
        cancelling.close().await.expect("cancel reconnect");
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(cancelling.snapshot().state, VncDesktopState::Closed);
        drop(listener);
    }

    #[tokio::test]
    async fn desktop_session_publishes_rich_cursor_and_clears_it() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            handshake_none(&mut stream, 4, 2, "cursor-desktop").await;

            let mut cursor_update = vec![0, 0, 0, 1];
            for value in [2_u16, 1, 2, 1] {
                cursor_update.extend_from_slice(&value.to_be_bytes());
            }
            cursor_update.extend_from_slice(&(-239_i32).to_be_bytes());
            cursor_update.extend_from_slice(&[0, 0, 255, 0, 0, 255, 0, 0, 0x80]);
            stream
                .write_all(&cursor_update)
                .await
                .expect("cursor update");

            let request = read_fixed::<_, 10>(&mut stream, Duration::from_secs(2))
                .await
                .expect("first incremental request");
            assert_eq!(&request[..2], &[3, 1]);
            release_rx.await.expect("release clear update");

            let mut clear_update = vec![0, 0, 0, 1];
            for value in [0_u16, 0, 0, 0] {
                clear_update.extend_from_slice(&value.to_be_bytes());
            }
            clear_update.extend_from_slice(&(-239_i32).to_be_bytes());
            stream.write_all(&clear_update).await.expect("clear update");

            let request = read_fixed::<_, 10>(&mut stream, Duration::from_secs(2))
                .await
                .expect("second incremental request");
            assert_eq!(&request[..2], &[3, 1]);
            let mut closed = [0_u8; 1];
            let read = tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut closed))
                .await
                .expect("close timeout");
            assert!(read.is_err(), "desktop connection should close at EOF");
        });

        let mut session = VncDesktopManager::new(VncConfig::new("127.0.0.1", port))
            .start()
            .expect("start");
        let snapshot = wait_snapshot(&session, |snapshot| snapshot.cursor.is_some()).await;
        let cursor = snapshot.cursor.as_ref().expect("published cursor");
        assert_eq!((cursor.hot_x, cursor.hot_y), (2, 1));
        assert_eq!((cursor.width, cursor.height), (2, 1));
        assert_eq!(cursor.rgba(), &[255, 0, 0, 255, 0, 0, 0, 0]);
        assert_eq!(snapshot.cursor_revision, 1);

        release_tx.send(()).expect("release clear update");
        let cleared = wait_snapshot(&session, |snapshot| {
            snapshot.cursor.is_none() && snapshot.cursor_revision == 2
        })
        .await;
        assert!(cleared.state.is_connected());

        session.close().await.expect("close");
        tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .expect("server timeout")
            .expect("server task");
    }

    impl VncDesktopSnapshot {
        fn is_connected_state(snapshot: &Self) -> bool {
            snapshot.state.is_connected()
        }
    }
}
