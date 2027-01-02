use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use orbit_domain::Machine;
use orbit_transport::{
    DirectTcpIpConnector, SftpEntry, SftpFileStat, SshConfig, SshConnection, TransportError,
};
use tokio_util::sync::CancellationToken;

use crate::browser::build_ssh_config;
use crate::error::RuntimeError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SftpDirectory {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<SftpEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedFile {
    pub local_path: PathBuf,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedDirectory {
    pub remote_path: String,
    pub local_path: PathBuf,
    pub files: u64,
    pub directories: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadedFile {
    pub remote_path: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalUploadFile {
    pub local_path: PathBuf,
    pub relative_path: String,
    pub size: u64,
}

pub const MAX_HEX_PREVIEW_BYTES: usize = 4 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HexPreview {
    pub path: String,
    pub bytes: Vec<u8>,
    pub total_size: u64,
    pub truncated: bool,
}

const MAX_FOLDER_UPLOAD_ENTRIES: usize = 10_000;
const MAX_FOLDER_UPLOAD_DEPTH: usize = 64;
const MAX_FOLDER_DOWNLOAD_ENTRIES: usize = 10_000;
const MAX_FOLDER_DOWNLOAD_DEPTH: usize = 64;
const MAX_FOLDER_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Default)]
struct DownloadTreeState {
    entries: usize,
    files: u64,
    directories: u64,
    bytes: u64,
}

pub const MAX_TEXT_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRevision {
    pub size: u64,
    pub modified_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Gbk,
    ShiftJis,
    EucJp,
    Big5,
}

impl TextEncoding {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Gbk => "GBK",
            Self::ShiftJis => "Shift_JIS",
            Self::EucJp => "EUC-JP",
            Self::Big5 => "Big5",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFile {
    pub path: String,
    pub content: String,
    pub revision: FileRevision,
    pub encoding: TextEncoding,
    pub line_ending: LineEnding,
}

#[allow(dead_code)]
pub(crate) async fn list_directory(
    machine: &Machine,
    known_hosts_file: &Path,
    path: &str,
) -> Result<SftpDirectory, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    list_directory_with_config(config, path).await
}

pub(crate) async fn list_directory_with_config(
    config: SshConfig,
    path: &str,
) -> Result<SftpDirectory, RuntimeError> {
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let requested = if path.trim().is_empty() { "." } else { path };
    let canonical = client.canonicalize(requested).await?;
    let entries = client.list_dir(&canonical).await?;
    let _ = client.close().await;
    let _ = connection.close().await;
    Ok(SftpDirectory {
        parent: parent_path(&canonical),
        path: canonical,
        entries,
    })
}

#[allow(dead_code)]
pub(crate) async fn download_file(
    machine: &Machine,
    known_hosts_file: &Path,
    remote_path: &str,
    local_path: &Path,
) -> Result<u64, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    download_file_with_config(config, remote_path, local_path).await
}

pub(crate) async fn download_file_with_config(
    config: SshConfig,
    remote_path: &str,
    local_path: &Path,
) -> Result<u64, RuntimeError> {
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let written = client
        .download(remote_path, local_path, &cancel, |_, _| {})
        .await?;
    let _ = client.close().await;
    let _ = connection.close().await;
    Ok(written)
}

#[allow(dead_code)]
pub(crate) async fn download_directory(
    machine: &Machine,
    known_hosts_file: &Path,
    remote_path: &str,
    local_parent: &Path,
) -> Result<DownloadedDirectory, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    download_directory_with_config(config, remote_path, local_parent).await
}

pub(crate) async fn download_directory_with_config(
    config: SshConfig,
    remote_path: &str,
    local_parent: &Path,
) -> Result<DownloadedDirectory, RuntimeError> {
    let remote_path = validate_remote_path(remote_path)?;
    if remote_path == "/" {
        return Err(RuntimeError::InvalidArgument(
            "不允许递归下载整个根目录".to_owned(),
        ));
    }
    let local_parent = fs::canonicalize(local_parent)
        .map_err(|error| RuntimeError::io("解析下载目录", local_parent, error))?;
    let metadata = fs::symlink_metadata(&local_parent)
        .map_err(|error| RuntimeError::io("检查下载目录", &local_parent, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(
            &local_parent,
            "下载位置不是普通目录",
        ));
    }
    let root_name = remote_path
        .rsplit('/')
        .next()
        .filter(|name| valid_local_component(name))
        .ok_or_else(|| RuntimeError::InvalidArgument("远端目录名称无法安全写入本地".to_owned()))?;
    let target = local_parent.join(root_name);
    if target.exists() {
        return Err(RuntimeError::InvalidArgument(format!(
            "本地目标目录已存在: {}",
            target.display()
        )));
    }
    fs::create_dir(&target).map_err(|error| RuntimeError::io("创建下载目录", &target, error))?;

    let cancel = CancellationToken::new();
    let outcome = async {
        let connection = SshConnection::connect(&config, cancel.clone()).await?;
        let client = connection.open_sftp(cancel.clone()).await?;
        let source = client
            .lstat(&remote_path)
            .await?
            .ok_or_else(|| conflict_error("源目录不存在"))?;
        if source.is_symlink {
            let _ = client.close().await;
            let _ = connection.close().await;
            return Err(RuntimeError::invalid_path(
                &remote_path,
                "源路径是符号链接，拒绝递归下载",
            ));
        }
        if !source.is_dir {
            let _ = client.close().await;
            let _ = connection.close().await;
            return Err(RuntimeError::InvalidArgument("源路径不是目录".to_owned()));
        }
        let mut state = DownloadTreeState::default();
        let result =
            download_directory_children(&client, &remote_path, &target, 0, &mut state, &cancel)
                .await;
        let _ = client.close().await;
        let _ = connection.close().await;
        result?;
        Ok(DownloadedDirectory {
            remote_path,
            local_path: target.clone(),
            files: state.files,
            directories: state.directories,
            bytes: state.bytes,
        })
    }
    .await;
    if outcome.is_err() {
        let _ = fs::remove_dir_all(&target);
    }
    outcome
}

fn download_directory_children<'a>(
    client: &'a orbit_transport::SftpClient,
    remote_directory: &'a str,
    local_directory: &'a Path,
    depth: usize,
    state: &'a mut DownloadTreeState,
    cancel: &'a CancellationToken,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), RuntimeError>> + Send + 'a>> {
    Box::pin(async move {
        if depth > MAX_FOLDER_DOWNLOAD_DEPTH {
            return Err(RuntimeError::InvalidArgument(format!(
                "目录下载层级超过上限 ({MAX_FOLDER_DOWNLOAD_DEPTH})"
            )));
        }
        for entry in client.list_dir(remote_directory).await? {
            state.entries += 1;
            if state.entries > MAX_FOLDER_DOWNLOAD_ENTRIES {
                return Err(RuntimeError::InvalidArgument(format!(
                    "目录下载项目数超过上限 ({MAX_FOLDER_DOWNLOAD_ENTRIES})"
                )));
            }
            if entry.is_symlink {
                return Err(RuntimeError::InvalidArgument(format!(
                    "不支持下载符号链接: {}",
                    entry.path
                )));
            }
            if !valid_local_component(&entry.name) {
                return Err(RuntimeError::InvalidArgument(format!(
                    "远端名称无法安全写入本地: {}",
                    entry.name
                )));
            }
            let destination = local_directory.join(&entry.name);
            if entry.is_dir {
                fs::create_dir(&destination)
                    .map_err(|error| RuntimeError::io("创建下载子目录", &destination, error))?;
                state.directories += 1;
                download_directory_children(
                    client,
                    &entry.path,
                    &destination,
                    depth + 1,
                    state,
                    cancel,
                )
                .await?;
            } else {
                let next_total = state.bytes.saturating_add(entry.size);
                if next_total > MAX_FOLDER_DOWNLOAD_BYTES {
                    return Err(RuntimeError::InvalidArgument(
                        "目录下载总大小超过 2 GiB 上限".to_owned(),
                    ));
                }
                // Enforce the total size limit against real progress too, not
                // only the directory listing's reported size.
                let baseline = state.bytes;
                let limit_exceeded = Arc::new(AtomicBool::new(false));
                let progress_flag = Arc::clone(&limit_exceeded);
                let file_cancel = cancel.child_token();
                let progress_cancel = file_cancel.clone();
                let downloaded = client
                    .download(
                        &entry.path,
                        &destination,
                        &file_cancel,
                        move |written, _| {
                            if baseline.saturating_add(written) > MAX_FOLDER_DOWNLOAD_BYTES {
                                progress_flag.store(true, Ordering::SeqCst);
                                progress_cancel.cancel();
                            }
                        },
                    )
                    .await;
                if limit_exceeded.load(Ordering::SeqCst) {
                    return Err(RuntimeError::InvalidArgument(
                        "目录下载总大小超过 2 GiB 上限".to_owned(),
                    ));
                }
                let downloaded = downloaded?;
                state.files += 1;
                state.bytes = state.bytes.saturating_add(downloaded);
            }
        }
        Ok(())
    })
}

fn valid_local_component(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('\0')
        && !name.contains('/')
        && !name.contains('\\')
}

#[allow(dead_code)]
pub(crate) async fn upload_file<F>(
    machine: &Machine,
    known_hosts_file: &Path,
    local_path: &Path,
    remote_path: &str,
    cancel: CancellationToken,
    on_progress: F,
) -> Result<u64, RuntimeError>
where
    F: FnMut(u64, Option<u64>) + Send,
{
    let config = build_ssh_config(machine, known_hosts_file)?;
    upload_file_with_config(config, local_path, remote_path, cancel, on_progress).await
}

pub(crate) async fn upload_file_with_config<F>(
    config: SshConfig,
    local_path: &Path,
    remote_path: &str,
    cancel: CancellationToken,
    on_progress: F,
) -> Result<u64, RuntimeError>
where
    F: FnMut(u64, Option<u64>) + Send,
{
    let remote_path = validate_remote_path(remote_path)?;
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let result = async {
        ensure_remote_parents(&client, &remote_path, &cancel).await?;
        client
            .upload(local_path, &remote_path, &cancel, on_progress)
            .await
            .map_err(RuntimeError::from)
    }
    .await;
    let _ = client.close().await;
    let _ = connection.close().await;
    result
}

async fn ensure_remote_parents(
    client: &orbit_transport::SftpClient,
    remote_path: &str,
    cancel: &CancellationToken,
) -> Result<(), RuntimeError> {
    let Some(parent) = parent_path(remote_path) else {
        return Ok(());
    };
    let mut current = String::new();
    for segment in parent.split('/').filter(|segment| !segment.is_empty()) {
        current.push('/');
        current.push_str(segment);
        if cancel.is_cancelled() {
            return Err(RuntimeError::Transport(TransportError::Cancelled));
        }
        match client.lstat(&current).await? {
            Some(stat) if stat.is_symlink => {
                return Err(RuntimeError::invalid_path(
                    &current,
                    "远端路径包含符号链接，拒绝写入",
                ));
            }
            Some(stat) if stat.is_dir => {}
            Some(_) => {
                return Err(conflict_error(&format!(
                    "远端路径 {} 已存在但不是目录",
                    current
                )));
            }
            None => {
                client.create_dir(&current).await?;
            }
        }
    }
    Ok(())
}

pub fn scan_upload_folder(root: &Path) -> Result<Vec<LocalUploadFile>, RuntimeError> {
    let root_name = root
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| RuntimeError::InvalidArgument("上传文件夹名称无效".to_owned()))?;
    let metadata = fs::symlink_metadata(root)
        .map_err(|error| RuntimeError::io("读取上传文件夹", root, error))?;
    if metadata.file_type().is_symlink() {
        return Err(RuntimeError::InvalidArgument(
            "不接受符号链接作为上传文件夹".to_owned(),
        ));
    }
    if !metadata.is_dir() {
        return Err(RuntimeError::InvalidArgument(
            "所选路径不是文件夹".to_owned(),
        ));
    }
    let mut files = Vec::new();
    let mut entries = 0_usize;
    scan_folder_children(root, root_name, 0, &mut entries, &mut files)?;
    files.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    Ok(files)
}

fn scan_folder_children(
    directory: &Path,
    relative_directory: &str,
    depth: usize,
    entries: &mut usize,
    files: &mut Vec<LocalUploadFile>,
) -> Result<(), RuntimeError> {
    if depth > MAX_FOLDER_UPLOAD_DEPTH {
        return Err(RuntimeError::InvalidArgument(format!(
            "上传文件夹层级超过上限 ({MAX_FOLDER_UPLOAD_DEPTH})"
        )));
    }
    let read_dir = fs::read_dir(directory)
        .map_err(|error| RuntimeError::io("读取上传文件夹", directory, error))?;
    let mut children = Vec::new();
    for entry in read_dir {
        let entry = entry.map_err(|error| RuntimeError::io("读取上传文件夹", directory, error))?;
        children.push(entry);
    }
    children.sort_by_key(|entry| entry.file_name());
    for entry in children {
        *entries += 1;
        if *entries > MAX_FOLDER_UPLOAD_ENTRIES {
            return Err(RuntimeError::InvalidArgument(format!(
                "上传文件夹项目数超过上限 ({MAX_FOLDER_UPLOAD_ENTRIES})"
            )));
        }
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| {
            RuntimeError::InvalidArgument("上传文件夹包含非 UTF-8 文件名".to_owned())
        })?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| RuntimeError::io("读取上传文件夹", &path, error))?;
        if metadata.file_type().is_symlink() {
            return Err(RuntimeError::InvalidArgument(format!(
                "上传文件夹包含符号链接: {relative_directory}/{name}"
            )));
        }
        let relative_path = format!("{relative_directory}/{name}");
        if metadata.is_dir() {
            scan_folder_children(&path, &relative_path, depth + 1, entries, files)?;
        } else if metadata.is_file() {
            files.push(LocalUploadFile {
                local_path: path,
                relative_path,
                size: metadata.len(),
            });
        } else {
            return Err(RuntimeError::InvalidArgument(format!(
                "上传文件夹包含不支持的文件类型: {relative_path}"
            )));
        }
    }
    Ok(())
}

#[allow(dead_code)]
pub(crate) async fn read_text_file(
    machine: &Machine,
    known_hosts_file: &Path,
    remote_path: &str,
) -> Result<TextFile, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    read_text_file_with_config(config, remote_path).await
}

pub(crate) async fn read_text_file_with_config(
    config: SshConfig,
    remote_path: &str,
) -> Result<TextFile, RuntimeError> {
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let result = client.read_file(remote_path, MAX_TEXT_FILE_BYTES).await;
    let _ = client.close().await;
    let _ = connection.close().await;
    let (data, stat) = result?;
    decode_text_file(remote_path, data, stat)
}

#[allow(dead_code)]
pub(crate) async fn read_hex_preview(
    machine: &Machine,
    known_hosts_file: &Path,
    remote_path: &str,
) -> Result<HexPreview, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    read_hex_preview_with_config(config, remote_path).await
}

pub(crate) async fn read_hex_preview_with_config(
    config: SshConfig,
    remote_path: &str,
) -> Result<HexPreview, RuntimeError> {
    let remote_path = validate_remote_path(remote_path)?;
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let result = client
        .read_prefix(&remote_path, MAX_HEX_PREVIEW_BYTES)
        .await;
    let _ = client.close().await;
    let _ = connection.close().await;
    let (bytes, stat, truncated) = result?;
    Ok(HexPreview {
        path: remote_path,
        bytes,
        total_size: stat.size,
        truncated: truncated || stat.size > MAX_HEX_PREVIEW_BYTES as u64,
    })
}

#[allow(dead_code)]
pub(crate) async fn save_text_file(
    machine: &Machine,
    known_hosts_file: &Path,
    remote_path: &str,
    content: &str,
    expected: Option<&FileRevision>,
    encoding: TextEncoding,
    line_ending: LineEnding,
) -> Result<TextFile, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    save_text_file_with_config(
        config,
        remote_path,
        content,
        expected,
        encoding,
        line_ending,
    )
    .await
}

pub(crate) async fn save_text_file_with_config(
    config: SshConfig,
    remote_path: &str,
    content: &str,
    expected: Option<&FileRevision>,
    encoding: TextEncoding,
    line_ending: LineEnding,
) -> Result<TextFile, RuntimeError> {
    let bytes = encode_text_file(content, encoding, line_ending)?;
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let expected_stat = expected.map(|expected| SftpFileStat {
        size: expected.size,
        modified_ms: expected.modified_ms,
        is_dir: false,
        is_file: true,
        is_symlink: false,
    });
    let result = client
        .write_file(remote_path, &bytes, expected_stat.as_ref())
        .await;
    let _ = client.close().await;
    let _ = connection.close().await;
    let stat = result?;
    Ok(TextFile {
        path: remote_path.to_owned(),
        content: content.to_owned(),
        revision: FileRevision {
            size: stat.size,
            modified_ms: stat.modified_ms,
        },
        encoding,
        line_ending,
    })
}

fn decode_text_file(
    remote_path: &str,
    data: Vec<u8>,
    stat: SftpFileStat,
) -> Result<TextFile, RuntimeError> {
    let (encoding, text) = decode_text_bytes(&data)?;
    let (line_ending, content) = normalize_line_endings(&text);
    Ok(TextFile {
        path: remote_path.to_owned(),
        content,
        revision: FileRevision {
            size: stat.size,
            modified_ms: stat.modified_ms,
        },
        encoding,
        line_ending,
    })
}

fn decode_text_bytes(data: &[u8]) -> Result<(TextEncoding, String), RuntimeError> {
    if let Some(rest) = data.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let text = std::str::from_utf8(rest).map_err(|_| invalid_text_error())?;
        ensure_not_binary(text)?;
        return Ok((TextEncoding::Utf8Bom, text.to_owned()));
    }
    if let Some(rest) = data.strip_prefix(&[0xFF, 0xFE]) {
        let text = decode_utf16(rest, true)?;
        ensure_not_binary(&text)?;
        return Ok((TextEncoding::Utf16Le, text));
    }
    if let Some(rest) = data.strip_prefix(&[0xFE, 0xFF]) {
        let text = decode_utf16(rest, false)?;
        ensure_not_binary(&text)?;
        return Ok((TextEncoding::Utf16Be, text));
    }
    if let Ok(text) = std::str::from_utf8(data) {
        ensure_not_binary(text)?;
        return Ok((TextEncoding::Utf8, text.to_owned()));
    }
    let mut best: Option<(i64, TextEncoding, String)> = None;
    for (encoding, decoder) in [
        (TextEncoding::ShiftJis, encoding_rs::SHIFT_JIS),
        (TextEncoding::EucJp, encoding_rs::EUC_JP),
        (TextEncoding::Big5, encoding_rs::BIG5),
        (TextEncoding::Gbk, encoding_rs::GBK),
    ] {
        let (text, had_errors) = decoder.decode_without_bom_handling(data);
        if had_errors {
            continue;
        }
        let text = text.into_owned();
        if ensure_not_binary(&text).is_err() {
            continue;
        }
        let score = legacy_text_score(&text, encoding);
        if best
            .as_ref()
            .is_none_or(|(best_score, _, _)| score > *best_score)
        {
            best = Some((score, encoding, text));
        }
    }
    best.map(|(_, encoding, text)| (encoding, text))
        .ok_or_else(invalid_text_error)
}

fn legacy_text_score(text: &str, encoding: TextEncoding) -> i64 {
    const COMMON_CJK: &str = concat!(
        "的一是不了人在有我他这們們中来來上大为為和国國地到以说說时時要就出会會可也你",
        "对對生能而子那得于於着著下自之年过過发發后後作里裡用道行所然家种種事成方多经經",
        "么麼去法学學如都同现現当當没沒动動面起看定天分还還进進好小部其些主样樣理心她本",
        "前开開但因只从從想实實日军軍者意无力力它与與长長把机機十民第公此已工使情明性知",
        "全三又关關点點正业業外将將两兩高间間由问問很最重并並物手应應战戰向头頭文体體政",
        "美相见見被利什二等产產或新己制身果加西月话話合回特代内內信表化老给給世位次度门",
        "門任常先海通教儿兒原东東声聲提立及比员員解水名真论論处處走义義各入几幾口认認条",
        "條平系气氣题題活更别別打女变變四神总總何电電数數安少报報才结結反受目太量再感建",
        "务務做接必场場件计計管期市直德资資命山金指克许許统統区區保至队隊形社便空决決治",
        "展马馬科司五基眼书書非则則听聽白却卻界达達光放强強即像难難且权權思王象完设設式色",
        "路记記南品住告类類求据據程北边邊死张張该該交规規万萬取拉格望觉覺术術领領共确確",
        "传傳师師观觀清今切院让讓识識候带帶导導争爭运運笑飞飛风風步改收根干造言联聯持组",
        "組每济濟车車亲親极極林服快办辦议議往元英士证證近失转轉夫令准布始怎呢存未远遠叫",
        "台单單影具罗羅字爱愛击擊流备備兵连連调調深商算质質团團集百需价價花党黨华華城石",
        "级級整府离離况況亚亞请請技际際约約示复復病息究线線似官火断斷精满滿支视視消越器",
        "容照须須九增研写寫称稱企八功吗嗎包片史委乎查轻易易早曾除农農找装裝广廣显顯吧阿",
        "李标標谈談吃图圖念六引历歷首医醫局突专專费費号號尽盡另周较較注语語仅僅考落青随",
        "隨选選列武红紅响響虽雖推势勢参參希古众眾构構房半节節土投某案黑维維革划劃敌敵致",
        "陈陳律足态態护護七兴興派孩验驗责責营營星够夠章音跟志底站严嚴巴例防族供效续續施",
        "留讲講型料终終答紧緊黄黃绝絕奇察母京段依批群项項故按河米围圍江织織害斗双雙境客",
        "纪紀采举舉杀殺攻父苏蘇密低朝友诉訴止细細愿願千值仍男钱錢破网網热熱助倒育属屬坐",
        "帝限船脸臉职職速刻乐樂否刚剛威毛状狀率甚独獨球般普怕弹彈校苦创創假久错錯承印晚",
        "兰蘭试試股拿脑腦预預谁誰益阳陽若哪微尼继繼送急血惊驚伤傷素药藥适適波夜省初喜卫",
        "衛源食险險待述陆陸习習置居劳勞财財环環排福纳納欢歡雷警获獲模充负負云雲停木游龙",
        "龍树樹疑层層冷洲冲沖射略范竟句室异異激汉漢村哈策演简簡卡罪判担擔州静靜退既衣",
        "您宗积積余痛检檢差富灵靈协協角占配征修皮挥揮胜勝降阶階审審沉坚堅善妈媽刘劉读讀",
        "啊超免压壓银銀买買皇养養伊怀懷执執副乱亂抗犯追帮幫宣佛岁歲航优優怪香著田铁鐵",
        "控税稅左右份穿艺藝背阵陣草脚概恶惡块塊顿頓敢守酒岛島托央户戶烈洋哥索胡款靠评",
        "評版宝寶座释釋景顾顧弟登货貨互付伯慢欧歐换換闻聞危忙核暗姐介坏壞讨討丽麗良序升",
        "监監临臨亮露永呼味野架域沙掉括舰艦鱼魚杂雜误誤湾灣吉减減编編楚肯测測败敗屋跑梦",
        "夢散温溫困剑劍渐漸封救贵貴枪槍缺楼樓县縣尚毫移娘朋画畫班智亦耳恩短掌恐遗遺固席",
        "松秘谢謝鲁魯遇康虑慮幸均销銷钟鐘诗詩藏赶趕剧劇票损損忽巨炮旧舊端探湖录錄叶葉春",
        "乡鄉附吸予礼禮港雨呀板庭妇婦归歸睛饭飯额額含顺順输輸摇搖招婚脱脫补補谓謂督毒油",
        "疗療旅泽澤材灭滅逐莫笔筆亡鲜鮮词詞圣聖择擇寻尋厂廠睡博勒烟煙授诺諾伦倫岸奥奧唐",
        "卖賣俄炸载載洛健堂旁宫宮喝借君禁阴陰园園谋謀宋避抓荣榮姑孙孫逃牙束跳顶頂玉镇鎮",
        "雪午练練迫爷爺篇肉嘴馆館遍凡础礎洞卷坦牛宁寧纸紙诸諸训訓私庄莊祖丝絲翻暴森塔默",
        "握戏戲隐隱熟骨访訪弱蒙歌店鬼软軟典欲萨薩伙遭盘盤爸扩擴盖蓋弄雄稳穩忘亿億刺拥擁",
        "徒姆杨楊齐齊赛賽趣曲刀床迎冰虚虛玩析窗醒妻透购購替塞努休虎扬揚途侵刑绿綠兄迅套",
        "贸貿毕畢唯谷轮輪库庫迹跡尤竞競街促延震弃棄甲伟偉麻川申缓緩潜潛闪閃售灯燈针針哲",
        "络絡抵朱埃抱鼓植纯純夏忍页頁杰傑筑折郑鄭贝貝尊吴吳秀混臣雅振染盛怒舞圆圓搞狂措",
        "姓残殘秋培迷诚誠宽寬宇猛摆擺梅毁毀伸摩盟末乃悲拍丁赵趙硬麦麥蒋蔣操耶阻订訂彩抽",
        "赞讚魔纷紛沿喊违違妹浪汇匯币幣丰豐蓝藍殊献獻桌啦瓦莱萊援译譯夺奪汽烧燒距裁偏符",
        "勇触觸课課敬尾仪儀旅"
    );
    let japanese = matches!(encoding, TextEncoding::ShiftJis | TextEncoding::EucJp);
    let mut score = 0_i64;
    for character in text.chars() {
        if character.is_ascii() {
            continue;
        }
        if matches!(character, '\u{3040}'..='\u{30FF}') {
            score += if japanese { 12 } else { -8 };
        } else if matches!(character, '\u{FF61}'..='\u{FF9F}') {
            score += if japanese { 1 } else { -2 };
        } else if matches!(character, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}') {
            score += if COMMON_CJK.contains(character) {
                4
            } else {
                -1
            };
        } else if matches!(character, '\u{3000}'..='\u{303F}' | '\u{FF01}'..='\u{FF60}') {
            score += 1;
        } else if character.is_control() || character == '\u{FFFD}' {
            score -= 50;
        } else {
            score -= 1;
        }
    }
    score
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, RuntimeError> {
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(invalid_text_error());
    }
    let units: Vec<u16> = pairs
        .iter()
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes(*pair)
            } else {
                u16::from_be_bytes(*pair)
            }
        })
        .collect();
    String::from_utf16(&units).map_err(|_| invalid_text_error())
}

fn ensure_not_binary(text: &str) -> Result<(), RuntimeError> {
    let suspicious = text
        .chars()
        .any(|ch| ch == '\0' || (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')));
    if suspicious {
        return Err(RuntimeError::InvalidArgument(
            "文件包含二进制内容，无法用文本编辑器打开".to_owned(),
        ));
    }
    Ok(())
}

fn invalid_text_error() -> RuntimeError {
    RuntimeError::InvalidArgument(
        "文件不是可识别的文本编码（支持 UTF-8 / UTF-16 / GBK / Shift_JIS / EUC-JP / Big5）"
            .to_owned(),
    )
}

fn normalize_line_endings(text: &str) -> (LineEnding, String) {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    let line_ending = if crlf > 0 && crlf >= lf {
        LineEnding::Crlf
    } else {
        LineEnding::Lf
    };
    let normalized = if text.contains("\r\n") {
        text.replace("\r\n", "\n")
    } else {
        text.to_owned()
    };
    (line_ending, normalized)
}

fn encode_text_file(
    content: &str,
    encoding: TextEncoding,
    line_ending: LineEnding,
) -> Result<Vec<u8>, RuntimeError> {
    if content.contains('\0') {
        return Err(RuntimeError::InvalidArgument(
            "文本内容包含 NUL 字符，拒绝保存".to_owned(),
        ));
    }
    let normalized = content.replace("\r\n", "\n");
    let body = match line_ending {
        LineEnding::Lf => normalized,
        LineEnding::Crlf => normalized.replace('\n', "\r\n"),
    };
    let bytes = match encoding {
        TextEncoding::Utf8 => body.into_bytes(),
        TextEncoding::Utf8Bom => {
            let mut bytes = vec![0xEF, 0xBB, 0xBF];
            bytes.extend_from_slice(body.as_bytes());
            bytes
        }
        TextEncoding::Utf16Le => encode_utf16(&body, true),
        TextEncoding::Utf16Be => encode_utf16(&body, false),
        TextEncoding::Gbk => {
            let (encoded, _, had_errors) = encoding_rs::GBK.encode(&body);
            if had_errors {
                return Err(RuntimeError::InvalidArgument(
                    "内容包含 GBK 无法表示的字符，请改用 UTF-8 另存".to_owned(),
                ));
            }
            encoded.into_owned()
        }
        TextEncoding::ShiftJis => {
            let (encoded, _, had_errors) = encoding_rs::SHIFT_JIS.encode(&body);
            if had_errors {
                return Err(RuntimeError::InvalidArgument(
                    "内容包含 Shift_JIS 无法表示的字符，请改用 UTF-8 另存".to_owned(),
                ));
            }
            encoded.into_owned()
        }
        TextEncoding::EucJp => {
            let (encoded, _, had_errors) = encoding_rs::EUC_JP.encode(&body);
            if had_errors {
                return Err(RuntimeError::InvalidArgument(
                    "内容包含 EUC-JP 无法表示的字符，请改用 UTF-8 另存".to_owned(),
                ));
            }
            encoded.into_owned()
        }
        TextEncoding::Big5 => {
            let (encoded, _, had_errors) = encoding_rs::BIG5.encode(&body);
            if had_errors {
                return Err(RuntimeError::InvalidArgument(
                    "内容包含 Big5 无法表示的字符，请改用 UTF-8 另存".to_owned(),
                ));
            }
            encoded.into_owned()
        }
    };
    if bytes.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err(RuntimeError::InvalidArgument(format!(
            "文件超过编辑器上限 ({MAX_TEXT_FILE_BYTES} 字节)"
        )));
    }
    Ok(bytes)
}

fn encode_utf16(text: &str, little_endian: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    if little_endian {
        bytes.extend_from_slice(&[0xFF, 0xFE]);
    } else {
        bytes.extend_from_slice(&[0xFE, 0xFF]);
    }
    for unit in text.encode_utf16() {
        let encoded = if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        bytes.extend_from_slice(&encoded);
    }
    bytes
}

#[allow(dead_code)]
pub(crate) async fn create_directory(
    machine: &Machine,
    known_hosts_file: &Path,
    remote_path: &str,
) -> Result<String, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    create_directory_with_config(config, remote_path).await
}

pub(crate) async fn create_directory_with_config(
    config: SshConfig,
    remote_path: &str,
) -> Result<String, RuntimeError> {
    let path = validate_remote_path(remote_path)?;
    if path == "/" {
        return Err(RuntimeError::InvalidArgument("目录路径无效".to_owned()));
    }
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let outcome = async {
        if client.stat(&path).await?.is_some() {
            return Err(conflict_error("目标路径已存在"));
        }
        client.create_dir(&path).await.map_err(RuntimeError::from)?;
        Ok(path.clone())
    }
    .await;
    let _ = client.close().await;
    let _ = connection.close().await;
    outcome
}

#[allow(dead_code)]
pub(crate) async fn rename_entry(
    machine: &Machine,
    known_hosts_file: &Path,
    old_path: &str,
    new_path: &str,
) -> Result<String, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    rename_entry_with_config(config, old_path, new_path).await
}

pub(crate) async fn rename_entry_with_config(
    config: SshConfig,
    old_path: &str,
    new_path: &str,
) -> Result<String, RuntimeError> {
    let old_path = validate_remote_path(old_path)?;
    let new_path = validate_remote_path(new_path)?;
    if old_path == "/" || new_path == "/" {
        return Err(RuntimeError::InvalidArgument("不能重命名根目录".to_owned()));
    }
    if old_path == new_path {
        return Ok(new_path);
    }
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let outcome = async {
        if client.stat(&old_path).await?.is_none() {
            return Err(conflict_error("源路径不存在"));
        }
        if client.stat(&new_path).await?.is_some() {
            return Err(conflict_error("目标路径已存在"));
        }
        client
            .rename(&old_path, &new_path)
            .await
            .map_err(RuntimeError::from)?;
        Ok(new_path.clone())
    }
    .await;
    let _ = client.close().await;
    let _ = connection.close().await;
    outcome
}

#[allow(dead_code)]
pub(crate) async fn set_permissions(
    machine: &Machine,
    known_hosts_file: &Path,
    remote_path: &str,
    mode: u32,
) -> Result<(), RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    set_permissions_with_config(config, remote_path, mode).await
}

pub(crate) async fn set_permissions_with_config(
    config: SshConfig,
    remote_path: &str,
    mode: u32,
) -> Result<(), RuntimeError> {
    let path = validate_remote_path(remote_path)?;
    if path == "/" {
        return Err(RuntimeError::InvalidArgument(
            "不允许修改根目录权限".to_owned(),
        ));
    }
    if mode > 0o7777 {
        return Err(RuntimeError::InvalidArgument(
            "权限模式必须在 0000 到 7777 之间".to_owned(),
        ));
    }
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let outcome = async {
        let Some(stat) = client.lstat(&path).await? else {
            return Err(conflict_error("目标路径不存在"));
        };
        if stat.is_symlink {
            return Err(RuntimeError::invalid_path(
                &path,
                "不允许修改符号链接的权限",
            ));
        }
        client
            .set_permissions(&path, mode)
            .await
            .map_err(RuntimeError::from)
    }
    .await;
    let _ = client.close().await;
    let _ = connection.close().await;
    outcome
}

const MAX_COPY_ENTRIES: usize = 10_000;
const MAX_COPY_DEPTH: usize = 64;
const MAX_COPY_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[allow(dead_code)]
pub(crate) async fn copy_entry(
    machine: &Machine,
    known_hosts_file: &Path,
    source_path: &str,
    target_path: &str,
) -> Result<String, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    copy_entry_with_config(config, source_path, target_path).await
}

pub(crate) async fn copy_entry_with_config(
    config: SshConfig,
    source_path: &str,
    target_path: &str,
) -> Result<String, RuntimeError> {
    let source_path = validate_remote_path(source_path)?;
    let target_path = validate_remote_path(target_path)?;
    if source_path == "/" {
        return Err(RuntimeError::InvalidArgument("不能复制根目录".to_owned()));
    }
    if source_path == target_path || is_descendant(&source_path, &target_path) {
        return Err(RuntimeError::InvalidArgument(
            "目标路径不能与源路径相同或位于源目录内部".to_owned(),
        ));
    }
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let outcome = async {
        let source = client
            .lstat(&source_path)
            .await?
            .ok_or_else(|| conflict_error("源路径不存在"))?;
        if source.is_symlink {
            return Err(RuntimeError::invalid_path(&source_path, "不能复制符号链接"));
        }
        if client.lstat(&target_path).await?.is_some() {
            return Err(conflict_error("目标路径已存在"));
        }
        if source.is_dir {
            let mut entry_count = 0_usize;
            let mut byte_count = 0_u64;
            if let Err(error) = copy_directory(
                &client,
                &source_path,
                &target_path,
                0,
                &mut entry_count,
                &mut byte_count,
                &cancel,
            )
            .await
            {
                remove_remote_tree(&client, &target_path).await;
                return Err(error);
            }
        } else {
            client
                .copy_file(&source_path, &target_path, &cancel)
                .await
                .map_err(RuntimeError::from)?;
        }
        Ok(target_path.clone())
    }
    .await;
    let _ = client.close().await;
    let _ = connection.close().await;
    outcome
}

fn copy_directory<'a>(
    client: &'a orbit_transport::SftpClient,
    source_path: &'a str,
    target_path: &'a str,
    depth: usize,
    entry_count: &'a mut usize,
    byte_count: &'a mut u64,
    cancel: &'a CancellationToken,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), RuntimeError>> + Send + 'a>> {
    Box::pin(async move {
        if depth > MAX_COPY_DEPTH {
            return Err(RuntimeError::InvalidArgument(format!(
                "目录复制层级超过上限 ({MAX_COPY_DEPTH})"
            )));
        }
        client
            .create_dir(target_path)
            .await
            .map_err(RuntimeError::from)?;
        for entry in client.list_dir(source_path).await? {
            *entry_count += 1;
            if *entry_count > MAX_COPY_ENTRIES {
                return Err(RuntimeError::InvalidArgument(format!(
                    "目录复制项目数超过上限 ({MAX_COPY_ENTRIES})"
                )));
            }
            if entry.is_symlink {
                return Err(RuntimeError::InvalidArgument(format!(
                    "不支持复制符号链接: {}",
                    entry.path
                )));
            }
            let target = join_remote_child(target_path, &entry.name);
            if entry.is_dir {
                copy_directory(
                    client,
                    &entry.path,
                    &target,
                    depth + 1,
                    entry_count,
                    byte_count,
                    cancel,
                )
                .await?;
            } else {
                let next_total = byte_count.saturating_add(entry.size);
                if next_total > MAX_COPY_BYTES {
                    return Err(RuntimeError::InvalidArgument(
                        "目录复制总大小超过 2 GiB 上限".to_owned(),
                    ));
                }
                client
                    .copy_file(&entry.path, &target, cancel)
                    .await
                    .map_err(RuntimeError::from)?;
                *byte_count = next_total;
            }
        }
        Ok(())
    })
}

async fn remove_remote_tree(client: &orbit_transport::SftpClient, path: &str) {
    let Ok(Some(stat)) = client.lstat(path).await else {
        return;
    };
    if stat.is_symlink {
        let _ = client.remove_file(path).await;
        return;
    }
    if stat.is_dir {
        if let Ok(entries) = client.list_dir(path).await {
            for entry in entries {
                Box::pin(remove_remote_tree(client, &entry.path)).await;
            }
        }
        let _ = client.remove_dir(path).await;
    } else {
        let _ = client.remove_file(path).await;
    }
}

fn is_descendant(parent: &str, candidate: &str) -> bool {
    if parent == "/" {
        return candidate != "/";
    }
    candidate
        .strip_prefix(parent)
        .is_some_and(|suffix| suffix.starts_with('/'))
}

fn join_remote_child(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{}/{}", parent.trim_end_matches('/'), name)
    }
}

#[allow(dead_code)]
pub(crate) async fn delete_entry(
    machine: &Machine,
    known_hosts_file: &Path,
    remote_path: &str,
) -> Result<(), RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    delete_entry_with_config(config, remote_path).await
}

pub(crate) async fn delete_entry_with_config(
    config: SshConfig,
    remote_path: &str,
) -> Result<(), RuntimeError> {
    let path = validate_remote_path(remote_path)?;
    if path == "/" {
        return Err(RuntimeError::InvalidArgument("不允许删除根目录".to_owned()));
    }
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let client = connection.open_sftp(cancel.clone()).await?;
    let outcome = async {
        let Some(stat) = client.lstat(&path).await? else {
            return Err(conflict_error("目标路径不存在"));
        };
        if stat.is_dir && !stat.is_symlink {
            client.remove_dir(&path).await.map_err(RuntimeError::from)
        } else {
            client.remove_file(&path).await.map_err(RuntimeError::from)
        }
    }
    .await;
    let _ = client.close().await;
    let _ = connection.close().await;
    outcome
}

fn conflict_error(message: &str) -> RuntimeError {
    RuntimeError::Transport(TransportError::SftpConflict(message.to_owned()))
}

fn validate_remote_path(path: &str) -> Result<String, RuntimeError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(RuntimeError::InvalidArgument("远端路径不能为空".to_owned()));
    }
    if !trimmed.starts_with('/') {
        return Err(RuntimeError::InvalidArgument(
            "远端路径必须是绝对路径".to_owned(),
        ));
    }
    if trimmed.contains('\0') {
        return Err(RuntimeError::InvalidArgument(
            "远端路径包含非法字符".to_owned(),
        ));
    }
    let mut parts = Vec::new();
    for part in trimmed.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                return Err(RuntimeError::InvalidArgument(
                    "远端路径不允许包含 ..".to_owned(),
                ));
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        Ok("/".to_owned())
    } else {
        Ok(format!("/{}", parts.join("/")))
    }
}

pub(crate) fn sanitize_download_name(remote_path: &str) -> String {
    let name = remote_path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let sanitized = name
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    let sanitized = sanitized.trim_matches('.').trim().to_owned();
    if sanitized.is_empty() {
        return "download".to_owned();
    }
    sanitized.chars().take(120).collect()
}

pub fn open_with_default_app(path: &Path) -> Result<(), RuntimeError> {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(path);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]).arg(path);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        command
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| RuntimeError::io("打开本机文件", path, error))
}

fn parent_path(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) => Some("/".to_owned()),
        Some(index) => Some(trimmed[..index].to_owned()),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::Duration;

    use orbit_domain::{MachineInput, SecretString};
    use rand::rngs::ThreadRng;
    use russh::keys::{Algorithm, PrivateKey};
    use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
    use russh::{Channel, ChannelId};
    use russh_sftp::protocol::{
        Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status,
        StatusCode, Version,
    };
    use tokio::net::TcpListener;
    use tokio::sync::Mutex as AsyncMutex;
    use tokio::task::JoinSet;

    use super::*;
    use crate::runtime::{NativeRuntime, RuntimePaths};

    const FILE_CONTENT: &[u8] = b"hello sftp\n";

    type UploadedFiles = Arc<AsyncMutex<HashMap<String, Vec<u8>>>>;
    type Directories = Arc<AsyncMutex<HashSet<String>>>;
    type Permissions = Arc<AsyncMutex<HashMap<String, u32>>>;
    type ProgressLog = Arc<std::sync::Mutex<Vec<(u64, Option<u64>)>>>;

    struct EmbeddedSftpServer {
        address: SocketAddr,
        cancel: CancellationToken,
        uploads: UploadedFiles,
        dirs: Directories,
        permissions: Permissions,
    }

    impl Drop for EmbeddedSftpServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    impl EmbeddedSftpServer {
        async fn start(password: &str, mut rng: ThreadRng) -> Self {
            let host_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("host key");
            let mut config = server::Config::default();
            config.keys = vec![host_key];
            config.auth_rejection_time = Duration::from_millis(10);
            config.auth_rejection_time_initial = Some(Duration::from_millis(10));
            config.inactivity_timeout = Some(Duration::from_secs(30));
            config.preferred = russh::Preferred {
                kex: std::borrow::Cow::Owned(vec![russh::kex::CURVE25519]),
                ..Default::default()
            };
            let config = Arc::new(config);
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind sftp");
            let address = listener.local_addr().expect("sftp addr");
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            let password: Arc<str> = password.into();
            let uploads: UploadedFiles = Arc::new(AsyncMutex::new(HashMap::new()));
            let uploads_for_loop = Arc::clone(&uploads);
            let dirs: Directories = Arc::new(AsyncMutex::new(HashSet::new()));
            let dirs_for_loop = Arc::clone(&dirs);
            let permissions: Permissions = Arc::new(AsyncMutex::new(HashMap::new()));
            let permissions_for_loop = Arc::clone(&permissions);
            tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted = listener.accept() => match accepted {
                            Ok((socket, _)) => {
                                let config = Arc::clone(&config);
                                let password = Arc::clone(&password);
                                let uploads = Arc::clone(&uploads_for_loop);
                                let dirs = Arc::clone(&dirs_for_loop);
                                let permissions = Arc::clone(&permissions_for_loop);
                                tasks.spawn(async move {
                                    let handler = SftpServerHandler {
                                        password,
                                        channels: Arc::new(AsyncMutex::new(HashMap::new())),
                                        uploads,
                                        dirs,
                                        permissions,
                                    };
                                    if let Ok((_handle, session)) =
                                        server::start_stream(config, socket, handler).await
                                    {
                                        let _ = session.await;
                                    }
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
            });
            Self {
                address,
                cancel,
                uploads,
                dirs,
                permissions,
            }
        }
    }

    struct SftpServerHandler {
        password: Arc<str>,
        channels: Arc<AsyncMutex<HashMap<ChannelId, Channel<Msg>>>>,
        uploads: UploadedFiles,
        dirs: Directories,
        permissions: Permissions,
    }

    impl server::Handler for SftpServerHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            _user: &str,
            password: &str,
        ) -> Result<Auth, Self::Error> {
            if password == self.password.as_ref() {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::reject())
            }
        }

        async fn channel_open_session(
            &mut self,
            channel: Channel<Msg>,
            reply: ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            self.channels.lock().await.insert(channel.id(), channel);
            reply.accept().await;
            Ok(())
        }

        async fn subsystem_request(
            &mut self,
            channel_id: ChannelId,
            name: &str,
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            if name == "sftp"
                && let Some(channel) = self.channels.lock().await.remove(&channel_id)
            {
                session.channel_success(channel_id)?;
                russh_sftp::server::run(
                    channel.into_stream(),
                    TestSftpHandler {
                        uploads: Arc::clone(&self.uploads),
                        dirs: Arc::clone(&self.dirs),
                        permissions: Arc::clone(&self.permissions),
                        ..TestSftpHandler::default()
                    },
                )
                .await;
                return Ok(());
            }
            session.channel_failure(channel_id)?;
            Ok(())
        }
    }

    #[derive(Default)]
    struct TestSftpHandler {
        version: Option<u32>,
        listed: bool,
        current_dir: Option<String>,
        handles: HashMap<Vec<u8>, String>,
        uploads: UploadedFiles,
        dirs: Directories,
        permissions: Permissions,
    }

    fn file_attributes(is_dir: bool, size: u64) -> FileAttributes {
        let mut attrs = FileAttributes::empty();
        if is_dir {
            attrs.set_dir(true);
        } else {
            attrs.set_regular(true);
        }
        attrs.size = Some(size);
        attrs
    }

    fn normalize_dir(path: &str) -> String {
        if path.is_empty() || path == "." {
            "/".to_owned()
        } else if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        }
    }

    impl russh_sftp::server::Handler for TestSftpHandler {
        type Error = StatusCode;

        fn unimplemented(&self) -> Self::Error {
            StatusCode::OpUnsupported
        }

        async fn init(
            &mut self,
            version: u32,
            _extensions: HashMap<String, String>,
        ) -> Result<Version, Self::Error> {
            self.version = Some(version);
            Ok(Version::new())
        }

        async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
            self.listed = false;
            let directory = normalize_dir(&path);
            self.current_dir = Some(directory.clone());
            Ok(Handle {
                id,
                handle: directory.into(),
            })
        }

        async fn readdir(&mut self, id: u32, _handle: SftpHandle) -> Result<Name, Self::Error> {
            if self.listed {
                return Err(StatusCode::Eof);
            }
            self.listed = true;
            let root = self.current_dir.clone().unwrap_or_else(|| "/".to_owned());
            let mut names = HashSet::new();
            let mut files = Vec::new();
            if root == "/" {
                names.insert("logs".to_owned());
                files.push(File::new("logs", file_attributes(true, 0)));
                names.insert("hello.txt".to_owned());
                files.push(File::new(
                    "hello.txt",
                    file_attributes(false, FILE_CONTENT.len() as u64),
                ));
            }
            for directory in self.dirs.lock().await.clone() {
                if let Some(name) = direct_child_name(&root, &directory)
                    && names.insert(name.clone())
                {
                    files.push(File::new(name, file_attributes(true, 0)));
                }
            }
            for (path, bytes) in self.uploads.lock().await.clone() {
                if let Some(name) = direct_child_name(&root, &path)
                    && names.insert(name.clone())
                {
                    files.push(File::new(name, file_attributes(false, bytes.len() as u64)));
                }
            }
            Ok(Name { id, files })
        }

        async fn open(
            &mut self,
            id: u32,
            filename: SftpString,
            pflags: OpenFlags,
            _attrs: FileAttributes,
        ) -> Result<Handle, Self::Error> {
            let path = normalize_dir(&filename);
            if pflags.contains(OpenFlags::WRITE) || pflags.contains(OpenFlags::CREATE) {
                let handle = path.as_bytes().to_vec();
                self.handles.insert(handle.clone(), path.clone());
                self.uploads.lock().await.insert(path, Vec::new());
                return Ok(Handle {
                    id,
                    handle: handle.into(),
                });
            }
            if path == "/hello.txt" {
                return Ok(Handle {
                    id,
                    handle: "hello.txt".into(),
                });
            }
            if self.uploads.lock().await.contains_key(&path) {
                return Ok(Handle {
                    id,
                    handle: path.into_bytes().into(),
                });
            }
            Err(StatusCode::NoSuchFile)
        }

        async fn read(
            &mut self,
            id: u32,
            handle: SftpHandle,
            offset: u64,
            len: u32,
        ) -> Result<Data, Self::Error> {
            let bytes = if handle.as_bytes() == b"hello.txt" {
                let uploads = self.uploads.lock().await;
                uploads
                    .get("/hello.txt")
                    .cloned()
                    .unwrap_or_else(|| FILE_CONTENT.to_vec())
            } else {
                let path = String::from_utf8_lossy(handle.as_bytes()).into_owned();
                let uploads = self.uploads.lock().await;
                uploads.get(&path).cloned().ok_or(StatusCode::NoSuchFile)?
            };
            let start = usize::try_from(offset).unwrap_or(usize::MAX);
            if start >= bytes.len() {
                return Err(StatusCode::Eof);
            }
            let end = usize::min(start.saturating_add(len as usize), bytes.len());
            Ok(Data {
                id,
                data: bytes[start..end].to_vec(),
            })
        }

        async fn write(
            &mut self,
            id: u32,
            handle: SftpHandle,
            offset: u64,
            data: Vec<u8>,
        ) -> Result<Status, Self::Error> {
            let Some(path) = self.handles.get(handle.as_bytes()).cloned() else {
                return Err(StatusCode::NoSuchFile);
            };
            let start = usize::try_from(offset).map_err(|_| StatusCode::Failure)?;
            let end = start.checked_add(data.len()).ok_or(StatusCode::Failure)?;
            let mut uploads = self.uploads.lock().await;
            let buffer = uploads.entry(path).or_default();
            if buffer.len() < end {
                buffer.resize(end, 0);
            }
            buffer[start..end].copy_from_slice(&data);
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: "Ok".to_owned(),
                language_tag: "en-US".to_owned(),
            })
        }

        async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, Self::Error> {
            let uploads = self.uploads.lock().await;
            let size = if handle.as_bytes() == b"hello.txt" {
                uploads
                    .get("/hello.txt")
                    .map(|bytes| bytes.len())
                    .unwrap_or(FILE_CONTENT.len()) as u64
            } else {
                let path = String::from_utf8_lossy(handle.as_bytes()).into_owned();
                uploads
                    .get(&path)
                    .map(|bytes| bytes.len() as u64)
                    .ok_or(StatusCode::NoSuchFile)?
            };
            Ok(Attrs {
                id,
                attrs: file_attributes(false, size),
            })
        }

        async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
            self.stat(id, path).await
        }

        async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
            let normalized = normalize_dir(&path);
            let upload_size = self
                .uploads
                .lock()
                .await
                .get(&normalized)
                .map(|bytes| bytes.len());
            let attrs = if let Some(size) = upload_size {
                file_attributes(false, size as u64)
            } else if normalized == "/hello.txt" {
                file_attributes(false, FILE_CONTENT.len() as u64)
            } else if self.dirs.lock().await.contains(&normalized)
                || normalized == "/"
                || normalized == "/logs"
            {
                file_attributes(true, 0)
            } else {
                return Err(StatusCode::NoSuchFile);
            };
            Ok(Attrs { id, attrs })
        }

        async fn setstat(
            &mut self,
            id: u32,
            path: SftpString,
            attrs: FileAttributes,
        ) -> Result<Status, Self::Error> {
            if let Some(mode) = attrs.permissions {
                self.permissions
                    .lock()
                    .await
                    .insert(normalize_dir(&path), mode & 0o7777);
            }
            Ok(ok_status(id))
        }

        async fn mkdir(
            &mut self,
            id: u32,
            path: SftpString,
            _attrs: FileAttributes,
        ) -> Result<Status, Self::Error> {
            let normalized = normalize_dir(&path);
            if !self.dirs.lock().await.insert(normalized) {
                return Err(StatusCode::Failure);
            }
            Ok(ok_status(id))
        }

        async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
            let normalized = normalize_dir(&path);
            let prefix = format!("{normalized}/");
            let has_children = self
                .uploads
                .lock()
                .await
                .keys()
                .any(|path| path.starts_with(&prefix))
                || self
                    .dirs
                    .lock()
                    .await
                    .iter()
                    .any(|path| path.starts_with(&prefix));
            if has_children {
                return Err(StatusCode::Failure);
            }
            if !self.dirs.lock().await.remove(&normalized) {
                return Err(StatusCode::NoSuchFile);
            }
            Ok(ok_status(id))
        }

        async fn rename(
            &mut self,
            id: u32,
            oldpath: SftpString,
            newpath: SftpString,
        ) -> Result<Status, Self::Error> {
            let old = normalize_dir(&oldpath);
            let new = normalize_dir(&newpath);
            let removed_file = self.uploads.lock().await.remove(&old);
            if let Some(bytes) = removed_file {
                self.uploads.lock().await.insert(new, bytes);
                return Ok(ok_status(id));
            }
            if self.dirs.lock().await.remove(&old) {
                self.dirs.lock().await.insert(new);
                return Ok(ok_status(id));
            }
            Err(StatusCode::NoSuchFile)
        }

        async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, Self::Error> {
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: "Ok".to_owned(),
                language_tag: "en-US".to_owned(),
            })
        }

        async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, Self::Error> {
            let path = normalize_dir(&filename);
            self.uploads.lock().await.remove(&path);
            self.handles.retain(|_, handle_path| handle_path != &path);
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: "Ok".to_owned(),
                language_tag: "en-US".to_owned(),
            })
        }

        async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
            Ok(Name {
                id,
                files: vec![File::dummy(normalize_dir(&path))],
            })
        }
    }

    fn ok_status(id: u32) -> Status {
        Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".to_owned(),
            language_tag: "en-US".to_owned(),
        }
    }

    fn direct_child_name(root: &str, path: &str) -> Option<String> {
        let prefix = if root == "/" {
            "/".to_owned()
        } else {
            format!("{}/", root.trim_end_matches('/'))
        };
        let child = path.strip_prefix(&prefix)?;
        (!child.is_empty() && !child.contains('/')).then(|| child.to_owned())
    }

    #[test]
    fn lists_sftp_directory_and_downloads_file_to_local_workspace() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server =
            server_runtime.block_on(EmbeddedSftpServer::start("sftp-password", rand::rng()));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Embedded SFTP".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("sftp-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust host key");

        let directory = runtime
            .list_sftp_directory_blocking(&node_id, ".")
            .expect("list directory");
        assert_eq!(directory.path, "/");
        assert_eq!(directory.parent, None);
        assert_eq!(directory.entries.len(), 2);
        assert_eq!(directory.entries[0].name, "logs");
        assert!(directory.entries[0].is_dir);
        assert_eq!(directory.entries[1].name, "hello.txt");
        assert!(!directory.entries[1].is_dir);
        assert_eq!(directory.entries[1].size, FILE_CONTENT.len() as u64);

        let downloaded = runtime
            .download_sftp_file_blocking(&node_id, "/hello.txt")
            .expect("download file");
        assert_eq!(downloaded.bytes, FILE_CONTENT.len() as u64);
        assert!(
            downloaded
                .local_path
                .starts_with(temp.path().join("downloads"))
        );
        assert_eq!(
            std::fs::read(&downloaded.local_path).expect("read downloaded file"),
            FILE_CONTENT
        );
    }

    #[test]
    fn scans_upload_folders_with_relative_paths_and_rejects_symlinks() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("bundle");
        std::fs::create_dir_all(root.join("nested")).expect("create directory");
        std::fs::write(root.join("first.txt"), b"first").expect("write first");
        std::fs::write(root.join("nested/second.txt"), b"second-file").expect("write second");

        let files = scan_upload_folder(&root).expect("scan folder");
        assert_eq!(
            files
                .iter()
                .map(|file| file.relative_path.as_str())
                .collect::<Vec<_>>(),
            vec!["bundle/first.txt", "bundle/nested/second.txt"]
        );
        assert_eq!(files[0].size, 5);
        assert_eq!(files[1].size, 11);

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.path().join("outside.txt"), root.join("outside-link"))
                .expect("create symlink");
            let error = scan_upload_folder(&root).expect_err("symlink must be rejected");
            assert_eq!(error.code(), "INVALID_ARGUMENT");
            assert!(error.to_string().contains("符号链接"));
        }
    }

    #[test]
    fn download_names_are_sanitized() {
        assert_eq!(sanitize_download_name("/var/log/app.log"), "app.log");
        assert_eq!(sanitize_download_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_download_name("/"), "download");
        assert_eq!(sanitize_download_name("/tmp/a b?c"), "a_b_c");
    }

    #[test]
    fn uploads_local_files_with_progress_and_cleans_up_cancelled_transfers() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server =
            server_runtime.block_on(EmbeddedSftpServer::start("sftp-password", rand::rng()));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Embedded SFTP Upload".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("sftp-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust host key");

        let content: Vec<u8> = (0..150 * 1024).map(|index| (index % 251) as u8).collect();
        let local = temp.path().join("upload-large.bin");
        std::fs::write(&local, &content).expect("write local file");
        let progress: ProgressLog = Arc::new(std::sync::Mutex::new(Vec::new()));
        let progress_sink = Arc::clone(&progress);
        let uploaded = runtime
            .upload_sftp_file_blocking(
                &node_id,
                &local,
                "/upload-large.bin",
                CancellationToken::new(),
                move |sent, total| {
                    progress_sink
                        .lock()
                        .expect("progress lock")
                        .push((sent, total));
                },
            )
            .expect("upload");
        assert_eq!(uploaded.remote_path, "/upload-large.bin");
        assert_eq!(uploaded.bytes, content.len() as u64);
        {
            let progress = progress.lock().expect("progress lock");
            assert!(!progress.is_empty());
            assert_eq!(
                progress.last().copied(),
                Some((content.len() as u64, Some(content.len() as u64)))
            );
        }
        let stored = server_runtime.block_on(async {
            server
                .uploads
                .lock()
                .await
                .get("/upload-large.bin")
                .cloned()
        });
        assert_eq!(stored.as_deref(), Some(content.as_slice()));

        let preview = runtime
            .read_sftp_hex_preview_blocking(&node_id, "/upload-large.bin")
            .expect("hex preview");
        assert_eq!(preview.bytes.len(), MAX_HEX_PREVIEW_BYTES);
        assert_eq!(preview.bytes, content[..MAX_HEX_PREVIEW_BYTES]);
        assert_eq!(preview.total_size, content.len() as u64);
        assert!(preview.truncated);

        runtime
            .upload_sftp_file_blocking(
                &node_id,
                &local,
                "/bundle/nested/upload-large.bin",
                CancellationToken::new(),
                |_, _| {},
            )
            .expect("upload nested path");
        assert!(server_runtime.block_on(async {
            let dirs = server.dirs.lock().await;
            dirs.contains("/bundle") && dirs.contains("/bundle/nested")
        }));
        let stored = server_runtime.block_on(async {
            server
                .uploads
                .lock()
                .await
                .get("/bundle/nested/upload-large.bin")
                .cloned()
        });
        assert_eq!(stored.as_deref(), Some(content.as_slice()));

        let cancel = CancellationToken::new();
        let cancel_from_progress = cancel.clone();
        let result = runtime.upload_sftp_file_blocking(
            &node_id,
            &local,
            "/cancelled.bin",
            cancel,
            move |sent, _| {
                if sent > 0 {
                    cancel_from_progress.cancel();
                }
            },
        );
        assert_eq!(result.expect_err("cancelled upload").code(), "SSH_ABORTED");
        let leftover = server_runtime
            .block_on(async { server.uploads.lock().await.get("/cancelled.bin").cloned() });
        assert_eq!(leftover, None);
    }

    #[test]
    fn reads_and_saves_text_files_with_conflict_detection() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server =
            server_runtime.block_on(EmbeddedSftpServer::start("sftp-password", rand::rng()));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Embedded SFTP Editor".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("sftp-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust host key");

        let loaded = runtime
            .read_sftp_text_file_blocking(&node_id, "/hello.txt")
            .expect("read text");
        assert_eq!(loaded.path, "/hello.txt");
        assert_eq!(loaded.content, "hello sftp\n");
        assert_eq!(loaded.revision.size, "hello sftp\n".len() as u64);
        assert_eq!(loaded.encoding, TextEncoding::Utf8);
        assert_eq!(loaded.line_ending, LineEnding::Lf);

        let updated = "hello sftp\nsaved from editor\n";
        let saved = runtime
            .save_sftp_text_file_blocking(
                &node_id,
                "/hello.txt",
                updated,
                Some(&loaded.revision),
                TextEncoding::Utf8,
                LineEnding::Lf,
            )
            .expect("save text");
        assert_eq!(saved.content, updated);
        assert_eq!(saved.revision.size, updated.len() as u64);
        let stored = server_runtime
            .block_on(async { server.uploads.lock().await.get("/hello.txt").cloned() });
        assert_eq!(stored.as_deref(), Some(updated.as_bytes()));

        let reloaded = runtime
            .read_sftp_text_file_blocking(&node_id, "/hello.txt")
            .expect("reload text");
        assert_eq!(reloaded.content, updated);
        assert_eq!(reloaded.revision, saved.revision);

        let remote_change = "remote changed this file\n";
        server_runtime.block_on(async {
            server
                .uploads
                .lock()
                .await
                .insert("/hello.txt".to_owned(), remote_change.as_bytes().to_vec());
        });
        let error = runtime
            .save_sftp_text_file_blocking(
                &node_id,
                "/hello.txt",
                "local edit\n",
                Some(&saved.revision),
                TextEncoding::Utf8,
                LineEnding::Lf,
            )
            .expect_err("conflict");
        assert_eq!(error.code(), "SFTP_CONFLICT");
        let stored = server_runtime
            .block_on(async { server.uploads.lock().await.get("/hello.txt").cloned() });
        assert_eq!(stored.as_deref(), Some(remote_change.as_bytes()));

        server_runtime.block_on(async {
            server
                .uploads
                .lock()
                .await
                .insert("/binary.dat".to_owned(), vec![0xff, 0xfe, 0x00]);
        });
        let error = runtime
            .read_sftp_text_file_blocking(&node_id, "/binary.dat")
            .expect_err("binary reject");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
    }

    #[test]
    fn preserves_encoding_and_line_endings_across_load_and_save() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server =
            server_runtime.block_on(EmbeddedSftpServer::start("sftp-password", rand::rng()));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Embedded SFTP Encodings".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("sftp-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust host key");

        let gbk_bytes = {
            let (encoded, _, had_errors) = encoding_rs::GBK.encode("中文内容\n");
            assert!(!had_errors);
            encoded.into_owned()
        };
        let shift_jis_bytes = {
            let (encoded, _, had_errors) =
                encoding_rs::SHIFT_JIS.encode("こんにちは世界\n日本語の設定ファイル\n");
            assert!(!had_errors);
            encoded.into_owned()
        };
        let euc_jp_bytes = {
            let (encoded, _, had_errors) =
                encoding_rs::EUC_JP.encode("こんにちは世界\n日本語の設定ファイル\n");
            assert!(!had_errors);
            encoded.into_owned()
        };
        let big5_bytes = {
            let (encoded, _, had_errors) = encoding_rs::BIG5.encode("繁體中文設定檔\n測試資料\n");
            assert!(!had_errors);
            encoded.into_owned()
        };
        let mut utf16le_bytes = vec![0xFF, 0xFE];
        for unit in "你好\r\nline2\r\n".encode_utf16() {
            utf16le_bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let mut bom_bytes = vec![0xEF, 0xBB, 0xBF];
        bom_bytes.extend_from_slice(b"bom text\n");
        server_runtime.block_on(async {
            let mut uploads = server.uploads.lock().await;
            uploads.insert("/crlf.txt".to_owned(), b"alpha\r\nbeta\r\n".to_vec());
            uploads.insert("/bom.txt".to_owned(), bom_bytes);
            uploads.insert("/utf16le.txt".to_owned(), utf16le_bytes);
            uploads.insert("/gbk.txt".to_owned(), gbk_bytes);
            uploads.insert("/shift-jis.txt".to_owned(), shift_jis_bytes);
            uploads.insert("/euc-jp.txt".to_owned(), euc_jp_bytes);
            uploads.insert("/big5.txt".to_owned(), big5_bytes);
        });

        let crlf = runtime
            .read_sftp_text_file_blocking(&node_id, "/crlf.txt")
            .expect("read crlf");
        assert_eq!(crlf.content, "alpha\nbeta\n");
        assert_eq!(crlf.encoding, TextEncoding::Utf8);
        assert_eq!(crlf.line_ending, LineEnding::Crlf);
        let saved = runtime
            .save_sftp_text_file_blocking(
                &node_id,
                "/crlf.txt",
                "alpha\nbeta\ngamma\n",
                Some(&crlf.revision),
                crlf.encoding,
                crlf.line_ending,
            )
            .expect("save crlf");
        assert_eq!(saved.line_ending, LineEnding::Crlf);
        let stored = server_runtime
            .block_on(async { server.uploads.lock().await.get("/crlf.txt").cloned() });
        assert_eq!(
            stored.as_deref(),
            Some(b"alpha\r\nbeta\r\ngamma\r\n".as_slice())
        );

        let bom = runtime
            .read_sftp_text_file_blocking(&node_id, "/bom.txt")
            .expect("read bom");
        assert_eq!(bom.encoding, TextEncoding::Utf8Bom);
        assert_eq!(bom.content, "bom text\n");
        runtime
            .save_sftp_text_file_blocking(
                &node_id,
                "/bom.txt",
                "bom changed\n",
                Some(&bom.revision),
                bom.encoding,
                bom.line_ending,
            )
            .expect("save bom");
        let stored =
            server_runtime.block_on(async { server.uploads.lock().await.get("/bom.txt").cloned() });
        assert_eq!(
            stored.as_deref(),
            Some(b"\xEF\xBB\xBFbom changed\n".as_slice())
        );

        let utf16 = runtime
            .read_sftp_text_file_blocking(&node_id, "/utf16le.txt")
            .expect("read utf16");
        assert_eq!(utf16.encoding, TextEncoding::Utf16Le);
        assert_eq!(utf16.line_ending, LineEnding::Crlf);
        assert_eq!(utf16.content, "你好\nline2\n");
        runtime
            .save_sftp_text_file_blocking(
                &node_id,
                "/utf16le.txt",
                "你好\n世界\n",
                Some(&utf16.revision),
                utf16.encoding,
                utf16.line_ending,
            )
            .expect("save utf16");
        let stored = server_runtime
            .block_on(async { server.uploads.lock().await.get("/utf16le.txt").cloned() });
        let mut expected_utf16 = vec![0xFF, 0xFE];
        for unit in "你好\r\n世界\r\n".encode_utf16() {
            expected_utf16.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(stored.as_deref(), Some(expected_utf16.as_slice()));

        let gbk = runtime
            .read_sftp_text_file_blocking(&node_id, "/gbk.txt")
            .expect("read gbk");
        assert_eq!(gbk.encoding, TextEncoding::Gbk);
        assert_eq!(gbk.content, "中文内容\n");
        let saved = runtime
            .save_sftp_text_file_blocking(
                &node_id,
                "/gbk.txt",
                "中文修改\n",
                Some(&gbk.revision),
                gbk.encoding,
                gbk.line_ending,
            )
            .expect("save gbk");
        assert_eq!(saved.encoding, TextEncoding::Gbk);
        let stored =
            server_runtime.block_on(async { server.uploads.lock().await.get("/gbk.txt").cloned() });
        let (expected_gbk, _, _) = encoding_rs::GBK.encode("中文修改\n");
        assert_eq!(stored.as_deref(), Some(expected_gbk.as_ref()));

        let shift_jis = runtime
            .read_sftp_text_file_blocking(&node_id, "/shift-jis.txt")
            .expect("read shift_jis");
        assert_eq!(shift_jis.encoding, TextEncoding::ShiftJis);
        assert_eq!(shift_jis.content, "こんにちは世界\n日本語の設定ファイル\n");
        let saved = runtime
            .save_sftp_text_file_blocking(
                &node_id,
                "/shift-jis.txt",
                "設定ファイルを更新\n",
                Some(&shift_jis.revision),
                shift_jis.encoding,
                shift_jis.line_ending,
            )
            .expect("save shift_jis");
        assert_eq!(saved.encoding, TextEncoding::ShiftJis);
        let stored = server_runtime
            .block_on(async { server.uploads.lock().await.get("/shift-jis.txt").cloned() });
        let (expected_shift_jis, _, _) = encoding_rs::SHIFT_JIS.encode("設定ファイルを更新\n");
        assert_eq!(stored.as_deref(), Some(expected_shift_jis.as_ref()));

        let euc_jp = runtime
            .read_sftp_text_file_blocking(&node_id, "/euc-jp.txt")
            .expect("read euc-jp");
        assert_eq!(euc_jp.encoding, TextEncoding::EucJp);
        assert_eq!(euc_jp.content, "こんにちは世界\n日本語の設定ファイル\n");
        let saved = runtime
            .save_sftp_text_file_blocking(
                &node_id,
                "/euc-jp.txt",
                "設定ファイルを更新\n",
                Some(&euc_jp.revision),
                euc_jp.encoding,
                euc_jp.line_ending,
            )
            .expect("save euc-jp");
        assert_eq!(saved.encoding, TextEncoding::EucJp);
        let stored = server_runtime
            .block_on(async { server.uploads.lock().await.get("/euc-jp.txt").cloned() });
        let (expected_euc_jp, _, _) = encoding_rs::EUC_JP.encode("設定ファイルを更新\n");
        assert_eq!(stored.as_deref(), Some(expected_euc_jp.as_ref()));

        let big5 = runtime
            .read_sftp_text_file_blocking(&node_id, "/big5.txt")
            .expect("read big5");
        assert_eq!(big5.encoding, TextEncoding::Big5);
        assert_eq!(big5.content, "繁體中文設定檔\n測試資料\n");
        let saved = runtime
            .save_sftp_text_file_blocking(
                &node_id,
                "/big5.txt",
                "繁體中文設定檔\n已更新\n",
                Some(&big5.revision),
                big5.encoding,
                big5.line_ending,
            )
            .expect("save big5");
        assert_eq!(saved.encoding, TextEncoding::Big5);
        let stored = server_runtime
            .block_on(async { server.uploads.lock().await.get("/big5.txt").cloned() });
        let (expected_big5, _, _) = encoding_rs::BIG5.encode("繁體中文設定檔\n已更新\n");
        assert_eq!(stored.as_deref(), Some(expected_big5.as_ref()));

        let error = runtime
            .save_sftp_text_file_blocking(
                &node_id,
                "/gbk.txt",
                "中文😀\n",
                Some(&saved.revision),
                TextEncoding::Gbk,
                LineEnding::Lf,
            )
            .expect_err("gbk cannot encode emoji");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
    }

    #[test]
    fn creates_renames_and_deletes_remote_entries_with_safety_checks() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server =
            server_runtime.block_on(EmbeddedSftpServer::start("sftp-password", rand::rng()));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Embedded SFTP File Ops".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("sftp-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust host key");

        let created = runtime
            .create_sftp_directory_blocking(&node_id, "/deploy/")
            .expect("create dir");
        assert_eq!(created, "/deploy");
        assert!(server_runtime.block_on(async { server.dirs.lock().await.contains("/deploy") }));
        let error = runtime
            .create_sftp_directory_blocking(&node_id, "/deploy")
            .expect_err("duplicate dir");
        assert_eq!(error.code(), "SFTP_CONFLICT");

        let error = runtime
            .create_sftp_directory_blocking(&node_id, "relative")
            .expect_err("relative path");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .rename_sftp_entry_blocking(&node_id, "/deploy", "/../escape")
            .expect_err("dotdot path");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .delete_sftp_entry_blocking(&node_id, "/")
            .expect_err("root delete");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .set_sftp_permissions_blocking(&node_id, "/", 0o755)
            .expect_err("root permissions");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .set_sftp_permissions_blocking(&node_id, "/deploy", 0o10000)
            .expect_err("invalid permission mode");
        assert_eq!(error.code(), "INVALID_ARGUMENT");

        let local = temp.path().join("rename-me.txt");
        std::fs::write(&local, b"rename content").expect("write local");
        runtime
            .upload_sftp_file_blocking(
                &node_id,
                &local,
                "/deploy/rename-me.txt",
                CancellationToken::new(),
                |_, _| {},
            )
            .expect("upload");
        let renamed = runtime
            .rename_sftp_entry_blocking(&node_id, "/deploy/rename-me.txt", "/deploy/renamed.txt")
            .expect("rename");
        assert_eq!(renamed, "/deploy/renamed.txt");
        runtime
            .set_sftp_permissions_blocking(&node_id, "/deploy/renamed.txt", 0o600)
            .expect("set permissions");
        assert_eq!(
            server_runtime.block_on(async {
                server
                    .permissions
                    .lock()
                    .await
                    .get("/deploy/renamed.txt")
                    .copied()
            }),
            Some(0o600)
        );
        let error = runtime
            .set_sftp_permissions_blocking(&node_id, "/deploy/missing.txt", 0o640)
            .expect_err("permissions missing target");
        assert_eq!(error.code(), "SFTP_CONFLICT");
        let copied = runtime
            .copy_sftp_entry_blocking(&node_id, "/deploy/renamed.txt", "/deploy/copied.txt")
            .expect("copy file");
        assert_eq!(copied, "/deploy/copied.txt");
        let stored = server_runtime.block_on(async {
            server
                .uploads
                .lock()
                .await
                .get("/deploy/renamed.txt")
                .cloned()
        });
        assert_eq!(stored.as_deref(), Some(b"rename content".as_slice()));
        assert!(server_runtime.block_on(async {
            !server
                .uploads
                .lock()
                .await
                .contains_key("/deploy/rename-me.txt")
        }));
        let stored = server_runtime.block_on(async {
            server
                .uploads
                .lock()
                .await
                .get("/deploy/copied.txt")
                .cloned()
        });
        assert_eq!(stored.as_deref(), Some(b"rename content".as_slice()));
        let error = runtime
            .copy_sftp_entry_blocking(&node_id, "/deploy/renamed.txt", "/deploy/copied.txt")
            .expect_err("copy conflict");
        assert_eq!(error.code(), "SFTP_CONFLICT");
        let error = runtime
            .copy_sftp_entry_blocking(
                &node_id,
                "/deploy/renamed.txt",
                "/deploy/renamed.txt/child.txt",
            )
            .expect_err("copy into source path");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .copy_sftp_entry_blocking(&node_id, "/missing.txt", "/deploy/new.txt")
            .expect_err("copy missing source");
        assert_eq!(error.code(), "SFTP_CONFLICT");

        runtime
            .create_sftp_directory_blocking(&node_id, "/deploy/source")
            .expect("create source dir");
        std::fs::write(&local, b"nested copy").expect("write nested");
        runtime
            .upload_sftp_file_blocking(
                &node_id,
                &local,
                "/deploy/source/nested.txt",
                CancellationToken::new(),
                |_, _| {},
            )
            .expect("upload nested");
        let download_parent = temp.path().join("recursive-downloads");
        std::fs::create_dir(&download_parent).expect("create download parent");
        let downloaded = runtime
            .download_sftp_directory_blocking(&node_id, "/deploy/source", &download_parent)
            .expect("download directory");
        assert_eq!(downloaded.files, 1);
        assert_eq!(downloaded.directories, 0);
        assert_eq!(downloaded.bytes, 11);
        assert_eq!(
            std::fs::read(downloaded.local_path.join("nested.txt")).expect("read downloaded"),
            b"nested copy"
        );
        let error = runtime
            .download_sftp_directory_blocking(&node_id, "/deploy/source", &download_parent)
            .expect_err("local directory conflict");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        std::fs::remove_dir_all(&downloaded.local_path).expect("clean downloaded directory");
        let copied_dir = runtime
            .copy_sftp_entry_blocking(&node_id, "/deploy/source", "/deploy/source-copy")
            .expect("copy directory");
        assert_eq!(copied_dir, "/deploy/source-copy");
        assert!(
            server_runtime
                .block_on(async { server.dirs.lock().await.contains("/deploy/source-copy") })
        );
        let nested_copy = server_runtime.block_on(async {
            server
                .uploads
                .lock()
                .await
                .get("/deploy/source-copy/nested.txt")
                .cloned()
        });
        assert_eq!(nested_copy.as_deref(), Some(b"nested copy".as_slice()));
        let error = runtime
            .copy_sftp_entry_blocking(&node_id, "/deploy/source", "/deploy/source-copy")
            .expect_err("directory copy conflict");
        assert_eq!(error.code(), "SFTP_CONFLICT");
        runtime
            .delete_sftp_entry_blocking(&node_id, "/deploy/source-copy/nested.txt")
            .expect("delete copied nested file");
        runtime
            .delete_sftp_entry_blocking(&node_id, "/deploy/source-copy")
            .expect("delete copied directory");
        runtime
            .delete_sftp_entry_blocking(&node_id, "/deploy/source/nested.txt")
            .expect("delete source nested file");
        runtime
            .delete_sftp_entry_blocking(&node_id, "/deploy/source")
            .expect("delete source directory");

        std::fs::write(&local, b"other").expect("write local");
        runtime
            .upload_sftp_file_blocking(
                &node_id,
                &local,
                "/deploy/target.txt",
                CancellationToken::new(),
                |_, _| {},
            )
            .expect("upload target");
        let error = runtime
            .rename_sftp_entry_blocking(&node_id, "/deploy/renamed.txt", "/deploy/target.txt")
            .expect_err("rename conflict");
        assert_eq!(error.code(), "SFTP_CONFLICT");

        runtime
            .delete_sftp_entry_blocking(&node_id, "/deploy/target.txt")
            .expect("delete file");
        runtime
            .delete_sftp_entry_blocking(&node_id, "/deploy/copied.txt")
            .expect("delete copied file");
        assert!(server_runtime.block_on(async {
            !server
                .uploads
                .lock()
                .await
                .contains_key("/deploy/target.txt")
        }));
        let error = runtime
            .delete_sftp_entry_blocking(&node_id, "/deploy")
            .expect_err("non-empty dir");
        assert_eq!(error.code(), "SSH_PROTOCOL_ERROR");

        runtime
            .delete_sftp_entry_blocking(&node_id, "/deploy/renamed.txt")
            .expect("delete remaining file");
        runtime
            .delete_sftp_entry_blocking(&node_id, "/deploy")
            .expect("delete dir");
        assert!(server_runtime.block_on(async { !server.dirs.lock().await.contains("/deploy") }));
    }
}
