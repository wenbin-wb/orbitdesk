use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use orbit_domain::Machine;
use orbit_transport::{DirectTcpIpConnector, SshConfig, SshConnection};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::browser::{browser_runtime, build_ssh_config};
use crate::error::RuntimeError;

const MAX_SEARCH_RESULTS: usize = 10_000;
const MAX_SEARCH_DEPTH: usize = 64;
const MAX_SEARCH_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_BATCH_RENAME_ENTRIES: usize = 1_000;
const MAX_ARCHIVE_MEMBERS: usize = 10_000;
const MAX_ARCHIVE_LIST_BYTES: usize = 4 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_REMOTE_URL_CHARS: usize = 2_048;
const MAX_FILENAME_BYTES: usize = 255;
const MAX_TEMPLATE_CHARS: usize = 255;
const MAX_REGEX_CHARS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteSearchEntryKind {
    File,
    Directory,
    Symlink,
}

impl RemoteSearchEntryKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Directory => "directory",
            Self::Symlink => "symlink",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSearchQuery {
    pub root: String,
    pub keyword: String,
    pub kind: Option<RemoteSearchEntryKind>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub modified_after_epoch: Option<i64>,
    pub modified_before_epoch: Option<i64>,
    pub max_depth: usize,
    pub max_results: usize,
}

impl RemoteSearchQuery {
    pub fn new(root: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            keyword: String::new(),
            kind: None,
            min_size: None,
            max_size: None,
            modified_after_epoch: None,
            modified_before_epoch: None,
            max_depth: 16,
            max_results: 1_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSearchEntry {
    pub relative_path: String,
    pub path: String,
    pub kind: RemoteSearchEntryKind,
    pub size: u64,
    pub modified_epoch: i64,
}

pub fn build_remote_search_command(query: &RemoteSearchQuery) -> Result<String, RuntimeError> {
    let root = validate_remote_absolute_path(&query.root)?;
    validate_search_query(query)?;
    Ok(format!(
        "find {} -xdev -mindepth 1 -maxdepth {} \\( -type f -o -type d -o -type l \\) -printf '%P\\0%y\\0%s\\0%T@\\0'",
        shell_quote(&root),
        query.max_depth
    ))
}

pub fn parse_remote_search_output(
    query: &RemoteSearchQuery,
    output: &[u8],
) -> Result<Vec<RemoteSearchEntry>, RuntimeError> {
    let root = validate_remote_absolute_path(&query.root)?;
    validate_search_query(query)?;
    if output.len() >= MAX_SEARCH_OUTPUT_BYTES {
        return Err(RuntimeError::InvalidArgument(
            "搜索输出达到大小上限，请缩小目录范围或增加筛选条件".to_owned(),
        ));
    }
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let Some(trimmed) = output.strip_suffix(&[0]) else {
        return Err(RuntimeError::InvalidArgument(
            "搜索输出被截断或格式不完整".to_owned(),
        ));
    };
    let mut fields = trimmed.split(|byte| *byte == 0);
    let keyword = query.keyword.trim().to_lowercase();
    let mut results = Vec::new();
    while let Some(relative) = fields.next() {
        let kind = fields.next().ok_or(search_output_error())?;
        let size = fields.next().ok_or(search_output_error())?;
        let modified = fields.next().ok_or(search_output_error())?;
        let relative_path = std::str::from_utf8(relative)
            .map_err(|_| RuntimeError::InvalidArgument("远端文件名不是 UTF-8".to_owned()))?;
        let relative_path = validate_search_relative_path(relative_path)?;
        let entry_kind = match kind {
            b"f" => RemoteSearchEntryKind::File,
            b"d" => RemoteSearchEntryKind::Directory,
            b"l" => RemoteSearchEntryKind::Symlink,
            _ => return Err(search_output_error()),
        };
        let size = std::str::from_utf8(size)
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or(search_output_error())?;
        let modified_epoch = std::str::from_utf8(modified)
            .ok()
            .and_then(|value| value.split('.').next())
            .and_then(|value| value.parse::<i64>().ok())
            .ok_or(search_output_error())?;
        if query.kind.is_some_and(|kind| kind != entry_kind) {
            continue;
        }
        if !keyword.is_empty() && !relative_path.to_lowercase().contains(&keyword) {
            continue;
        }
        if query.min_size.is_some_and(|minimum| size < minimum) {
            continue;
        }
        if query.max_size.is_some_and(|maximum| size > maximum) {
            continue;
        }
        if query
            .modified_after_epoch
            .is_some_and(|after| modified_epoch < after)
        {
            continue;
        }
        if query
            .modified_before_epoch
            .is_some_and(|before| modified_epoch > before)
        {
            continue;
        }
        results.push(RemoteSearchEntry {
            path: join_remote_path(&root, &relative_path),
            relative_path,
            kind: entry_kind,
            size,
            modified_epoch,
        });
        if results.len() > query.max_results {
            return Err(RuntimeError::InvalidArgument(format!(
                "匹配结果超过 {} 条，请缩小搜索范围",
                query.max_results
            )));
        }
    }
    Ok(results)
}

pub async fn search_remote_files(
    machine: &Machine,
    known_hosts_file: &Path,
    query: RemoteSearchQuery,
    cancel: CancellationToken,
) -> Result<Vec<RemoteSearchEntry>, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    search_remote_files_with_config(&config, query, cancel).await
}

pub async fn search_remote_files_with_config(
    config: &SshConfig,
    query: RemoteSearchQuery,
    cancel: CancellationToken,
) -> Result<Vec<RemoteSearchEntry>, RuntimeError> {
    let command = build_remote_search_command(&query)?;
    let output = run_remote_command_with_config(
        config,
        &command,
        MAX_SEARCH_OUTPUT_BYTES,
        Duration::from_secs(60),
        cancel,
    )
    .await?;
    parse_remote_search_output(&query, &output)
}

pub fn search_remote_files_blocking(
    machine: &Machine,
    known_hosts_file: &Path,
    query: RemoteSearchQuery,
) -> Result<Vec<RemoteSearchEntry>, RuntimeError> {
    browser_runtime()?.block_on(search_remote_files(
        machine,
        known_hosts_file,
        query,
        CancellationToken::new(),
    ))
}

pub fn export_search_json(entries: &[RemoteSearchEntry]) -> Result<String, RuntimeError> {
    let values = entries
        .iter()
        .map(|entry| {
            json!({
                "relative_path": entry.relative_path,
                "path": entry.path,
                "kind": entry.kind.label(),
                "size": entry.size,
                "modified_epoch": entry.modified_epoch,
            })
        })
        .collect::<Vec<Value>>();
    serde_json::to_string_pretty(&values)
        .map_err(|error| RuntimeError::Internal(format!("序列化搜索结果失败: {error}")))
}

pub fn export_search_csv(entries: &[RemoteSearchEntry]) -> String {
    let mut output = String::from("relative_path,path,kind,size,modified_epoch\n");
    for entry in entries {
        output.push_str(&csv_field(&entry.relative_path));
        output.push(',');
        output.push_str(&csv_field(&entry.path));
        output.push(',');
        output.push_str(entry.kind.label());
        output.push(',');
        output.push_str(&entry.size.to_string());
        output.push(',');
        output.push_str(&entry.modified_epoch.to_string());
        output.push('\n');
    }
    output
}

fn validate_search_query(query: &RemoteSearchQuery) -> Result<(), RuntimeError> {
    if query.max_depth == 0 || query.max_depth > MAX_SEARCH_DEPTH {
        return Err(RuntimeError::InvalidArgument(format!(
            "搜索深度必须在 1–{MAX_SEARCH_DEPTH} 之间"
        )));
    }
    if query.max_results == 0 || query.max_results > MAX_SEARCH_RESULTS {
        return Err(RuntimeError::InvalidArgument(format!(
            "搜索条数上限必须在 1–{MAX_SEARCH_RESULTS} 之间"
        )));
    }
    if query.keyword.chars().count() > MAX_TEMPLATE_CHARS || query.keyword.chars().any(control_char)
    {
        return Err(RuntimeError::InvalidArgument(
            "搜索关键词过长或包含控制字符".to_owned(),
        ));
    }
    if query
        .min_size
        .zip(query.max_size)
        .is_some_and(|(minimum, maximum)| minimum > maximum)
    {
        return Err(RuntimeError::InvalidArgument(
            "最小文件大小不能大于最大文件大小".to_owned(),
        ));
    }
    if query
        .modified_after_epoch
        .zip(query.modified_before_epoch)
        .is_some_and(|(after, before)| after > before)
    {
        return Err(RuntimeError::InvalidArgument(
            "起始修改时间不能晚于结束时间".to_owned(),
        ));
    }
    Ok(())
}

fn validate_search_relative_path(path: &str) -> Result<String, RuntimeError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.chars().any(control_char)
    {
        return Err(RuntimeError::InvalidArgument(
            "搜索结果包含不安全路径".to_owned(),
        ));
    }
    let parts = path.split('/').collect::<Vec<_>>();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return Err(RuntimeError::InvalidArgument(
            "搜索结果包含危险路径分量".to_owned(),
        ));
    }
    Ok(parts.join("/"))
}

fn search_output_error() -> RuntimeError {
    RuntimeError::InvalidArgument("远端搜索输出格式无效".to_owned())
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRenameRule {
    pub regex: bool,
    pub find: String,
    pub replace: String,
    pub replace_all: bool,
    pub prefix: String,
    pub suffix: String,
    pub start_number: u64,
    pub number_width: usize,
}

impl Default for BatchRenameRule {
    fn default() -> Self {
        Self {
            regex: false,
            find: String::new(),
            replace: String::new(),
            replace_all: true,
            prefix: String::new(),
            suffix: String::new(),
            start_number: 1,
            number_width: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRenameItem {
    pub source: String,
    pub target: String,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRenameConflict {
    pub source: String,
    pub target: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRenamePlan {
    pub root: String,
    pub items: Vec<BatchRenameItem>,
    pub conflicts: Vec<BatchRenameConflict>,
}

impl BatchRenamePlan {
    pub fn is_valid(&self) -> bool {
        self.conflicts.is_empty()
    }
}

pub fn plan_batch_rename(
    root: &str,
    names: &[String],
    rule: &BatchRenameRule,
) -> Result<BatchRenamePlan, RuntimeError> {
    let root = validate_remote_absolute_path(root)?;
    validate_batch_rename_rule(rule)?;
    if names.is_empty() || names.len() > MAX_BATCH_RENAME_ENTRIES {
        return Err(RuntimeError::InvalidArgument(format!(
            "批量重命名数量必须在 1–{MAX_BATCH_RENAME_ENTRIES} 之间"
        )));
    }
    let mut unique_names = HashSet::new();
    for name in names {
        validate_remote_name(name)?;
        if !unique_names.insert(name.as_str()) {
            return Err(RuntimeError::InvalidArgument(format!(
                "批量重命名列表包含重复项: {name}"
            )));
        }
    }
    let compiled = rule
        .regex
        .then(|| CompileRegex::compile(&rule.find))
        .transpose()?;
    let mut items = Vec::with_capacity(names.len());
    for (index, source_name) in names.iter().enumerate() {
        let number = rule
            .start_number
            .checked_add(index as u64)
            .ok_or_else(|| RuntimeError::InvalidArgument("批量重命名序号溢出".to_owned()))?;
        let numbered = format!("{:0width$}", number, width = rule.number_width.min(12));
        let expanded_replacement = expand_name_template(&rule.replace, source_name, &numbered);
        let mut target_name = if rule.find.is_empty() {
            source_name.clone()
        } else if let Some(regex) = compiled.as_ref() {
            regex.replace(source_name, &expanded_replacement, rule.replace_all)?
        } else if rule.replace_all {
            source_name.replace(&rule.find, &expanded_replacement)
        } else {
            source_name.replacen(&rule.find, &expanded_replacement, 1)
        };
        let prefix = expand_name_template(&rule.prefix, source_name, &numbered);
        let suffix = expand_name_template(&rule.suffix, source_name, &numbered);
        target_name = format!("{prefix}{target_name}{suffix}");
        validate_remote_name(&target_name)?;
        let source = join_remote_path(&root, source_name);
        let target = join_remote_path(&root, &target_name);
        items.push(BatchRenameItem {
            changed: source != target,
            source,
            target,
        });
    }

    let source_set = names.iter().map(String::as_str).collect::<HashSet<_>>();
    let mut target_owners = HashMap::<String, String>::new();
    let mut conflicts = Vec::new();
    for item in &items {
        if !item.changed {
            continue;
        }
        let target_name = remote_file_name(&item.target)?;
        if source_set.contains(target_name.as_str()) {
            conflicts.push(BatchRenameConflict {
                source: item.source.clone(),
                target: item.target.clone(),
                reason: "目标与本次批量操作中的源文件同名".to_owned(),
            });
        }
        if let Some(previous) = target_owners.insert(target_name, item.source.clone()) {
            conflicts.push(BatchRenameConflict {
                source: item.source.clone(),
                target: item.target.clone(),
                reason: format!("目标与 {previous} 的结果冲突"),
            });
        }
    }
    Ok(BatchRenamePlan {
        root,
        items,
        conflicts,
    })
}

pub fn build_batch_rename_command(plan: &BatchRenamePlan) -> Result<String, RuntimeError> {
    validate_rename_plan(plan)?;
    let changed = plan
        .items
        .iter()
        .filter(|item| item.changed)
        .collect::<Vec<_>>();
    let mut command = String::from("set -eu\n");
    command.push_str(&format!(
        "[ -d {} ] || {{ echo '批量重命名根目录不存在' >&2; exit 17; }}\n",
        shell_quote(&plan.root)
    ));
    for item in &changed {
        let source = shell_quote(&item.source);
        let target = shell_quote(&item.target);
        command.push_str(&format!(
            "if [ ! -e {source} ] && [ ! -L {source} ]; then echo '源文件不存在: {}' >&2; exit 18; fi\n",
            shell_escape_echo(&item.source)
        ));
        command.push_str(&format!(
            "if [ -e {target} ] || [ -L {target} ]; then echo '目标已存在: {}' >&2; exit 19; fi\n",
            shell_escape_echo(&item.target)
        ));
    }
    for item in changed {
        command.push_str(&format!(
            "mv {} {} || exit $?\n",
            shell_quote(&item.source),
            shell_quote(&item.target)
        ));
    }
    Ok(command)
}

pub async fn execute_batch_rename(
    machine: &Machine,
    known_hosts_file: &Path,
    plan: &BatchRenamePlan,
    cancel: CancellationToken,
) -> Result<usize, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    execute_batch_rename_with_config(&config, plan, cancel).await
}

pub async fn execute_batch_rename_with_config(
    config: &SshConfig,
    plan: &BatchRenamePlan,
    cancel: CancellationToken,
) -> Result<usize, RuntimeError> {
    let command = build_batch_rename_command(plan)?;
    let changed = plan.items.iter().filter(|item| item.changed).count();
    if changed == 0 {
        return Ok(0);
    }
    run_remote_command_with_config(config, &command, 64 * 1024, Duration::from_secs(60), cancel)
        .await?;
    Ok(changed)
}

pub fn execute_batch_rename_blocking(
    machine: &Machine,
    known_hosts_file: &Path,
    plan: &BatchRenamePlan,
) -> Result<usize, RuntimeError> {
    browser_runtime()?.block_on(execute_batch_rename(
        machine,
        known_hosts_file,
        plan,
        CancellationToken::new(),
    ))
}

fn validate_batch_rename_rule(rule: &BatchRenameRule) -> Result<(), RuntimeError> {
    for value in [&rule.find, &rule.replace, &rule.prefix, &rule.suffix] {
        if value.chars().count() > MAX_TEMPLATE_CHARS || value.chars().any(control_char) {
            return Err(RuntimeError::InvalidArgument(
                "重命名规则过长或包含控制字符".to_owned(),
            ));
        }
    }
    if rule.number_width == 0 || rule.number_width > 12 {
        return Err(RuntimeError::InvalidArgument(
            "编号宽度必须在 1–12 之间".to_owned(),
        ));
    }
    if rule.regex && rule.find.is_empty() {
        return Err(RuntimeError::InvalidArgument(
            "正则查找表达式不能为空".to_owned(),
        ));
    }
    if rule.regex && rule.find.chars().count() > MAX_REGEX_CHARS {
        return Err(RuntimeError::InvalidArgument("正则表达式过长".to_owned()));
    }
    Ok(())
}

fn expand_name_template(template: &str, name: &str, number: &str) -> String {
    let mut output = String::new();
    let mut remaining = template;
    while let Some(position) = remaining.find('{') {
        output.push_str(&remaining[..position]);
        let token = &remaining[position..];
        if let Some(rest) = token.strip_prefix("{name}") {
            output.push_str(name);
            remaining = rest;
        } else if let Some(rest) = token.strip_prefix("{n}") {
            output.push_str(number);
            remaining = rest;
        } else {
            output.push('{');
            remaining = &token[1..];
        }
    }
    output.push_str(remaining);
    output
}

fn validate_rename_plan(plan: &BatchRenamePlan) -> Result<(), RuntimeError> {
    let root = validate_remote_absolute_path(&plan.root)?;
    if root != plan.root {
        return Err(RuntimeError::InvalidArgument(
            "批量重命名计划根目录未规范化".to_owned(),
        ));
    }
    if !plan.conflicts.is_empty() {
        return Err(RuntimeError::InvalidArgument(
            "批量重命名计划存在冲突".to_owned(),
        ));
    }
    if plan.items.len() > MAX_BATCH_RENAME_ENTRIES {
        return Err(RuntimeError::InvalidArgument(
            "批量重命名计划条目过多".to_owned(),
        ));
    }
    let mut sources = HashSet::new();
    let mut targets = HashSet::new();
    for item in &plan.items {
        validate_remote_absolute_path(&item.source)?;
        validate_remote_absolute_path(&item.target)?;
        if remote_parent(&item.source) != root || remote_parent(&item.target) != root {
            return Err(RuntimeError::InvalidArgument(
                "批量重命名不能移动文件到其他目录".to_owned(),
            ));
        }
        if !sources.insert(item.source.as_str()) {
            return Err(RuntimeError::InvalidArgument(
                "批量重命名计划包含重复源文件".to_owned(),
            ));
        }
        if item.changed && !targets.insert(item.target.as_str()) {
            return Err(RuntimeError::InvalidArgument(
                "批量重命名计划包含重复目标".to_owned(),
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
enum RegexExpr {
    Empty,
    Literal(char),
    Any,
    Class {
        negated: bool,
        singles: Vec<char>,
        ranges: Vec<(char, char)>,
        builtin: Option<BuiltinClass>,
    },
    Start,
    End,
    Group(usize, Box<RegexExpr>),
    Sequence(Vec<RegexExpr>),
    Alternation(Vec<RegexExpr>),
    Repeat {
        inner: Box<RegexExpr>,
        min: usize,
        max: Option<usize>,
    },
}

#[derive(Debug, Clone, Copy)]
enum BuiltinClass {
    Digit,
    Word,
    Space,
}

#[derive(Debug, Clone)]
struct CompileRegex {
    expr: RegexExpr,
    groups: usize,
}

#[derive(Debug, Clone)]
struct RegexMatch {
    start: usize,
    end: usize,
    captures: Vec<String>,
}

impl CompileRegex {
    fn compile(pattern: &str) -> Result<Self, RuntimeError> {
        let mut parser = RegexParser {
            chars: pattern.chars().collect(),
            position: 0,
            groups: 0,
        };
        let expr = parser.parse_alternation(false)?;
        if parser.position != parser.chars.len() {
            return Err(RuntimeError::InvalidArgument(
                "正则表达式包含多余字符".to_owned(),
            ));
        }
        Ok(Self {
            expr,
            groups: parser.groups,
        })
    }

    fn replace(
        &self,
        source: &str,
        replacement: &str,
        replace_all: bool,
    ) -> Result<String, RuntimeError> {
        let chars = source.chars().collect::<Vec<_>>();
        let mut output = String::new();
        let mut cursor = 0;
        let mut search_from = 0;
        loop {
            let Some(found) = self.find_chars(&chars, search_from) else {
                output.extend(chars[cursor..].iter());
                break;
            };
            output.extend(chars[cursor..found.start].iter());
            output.push_str(&expand_regex_replacement(replacement, &found.captures)?);
            cursor = found.end;
            if !replace_all {
                output.extend(chars[cursor..].iter());
                break;
            }
            if found.start == found.end {
                if found.end >= chars.len() {
                    break;
                }
                search_from = found.end + 1;
            } else {
                search_from = found.end;
            }
        }
        Ok(output)
    }

    fn find_chars(&self, chars: &[char], from: usize) -> Option<RegexMatch> {
        for start in from..=chars.len() {
            let captures = vec![None; self.groups + 1];
            let states = match_expr(&self.expr, chars, start, captures);
            let Some((end, captures)) = states.into_iter().max_by_key(|(end, _)| *end) else {
                continue;
            };
            let mut captures = captures;
            captures[0] = Some((start, end));
            let captures = captures
                .into_iter()
                .map(|capture| {
                    capture
                        .map(|(start, end)| chars[start..end].iter().collect())
                        .unwrap_or_default()
                })
                .collect();
            return Some(RegexMatch {
                start,
                end,
                captures,
            });
        }
        None
    }
}

struct RegexParser {
    chars: Vec<char>,
    position: usize,
    groups: usize,
}

impl RegexParser {
    fn parse_alternation(&mut self, in_group: bool) -> Result<RegexExpr, RuntimeError> {
        let mut branches = vec![self.parse_sequence(in_group)?];
        while self.peek() == Some('|') {
            self.position += 1;
            branches.push(self.parse_sequence(in_group)?);
        }
        Ok(if branches.len() == 1 {
            branches.remove(0)
        } else {
            RegexExpr::Alternation(branches)
        })
    }

    fn parse_sequence(&mut self, in_group: bool) -> Result<RegexExpr, RuntimeError> {
        let mut nodes = Vec::new();
        while let Some(character) = self.peek() {
            if character == '|' || (in_group && character == ')') {
                break;
            }
            if character == ')' {
                return Err(RuntimeError::InvalidArgument(
                    "正则表达式包含未配对的右括号".to_owned(),
                ));
            }
            let mut atom = self.parse_atom()?;
            atom = self.parse_quantifier(atom)?;
            nodes.push(atom);
        }
        Ok(match nodes.len() {
            0 => RegexExpr::Empty,
            1 => nodes.remove(0),
            _ => RegexExpr::Sequence(nodes),
        })
    }

    fn parse_atom(&mut self) -> Result<RegexExpr, RuntimeError> {
        let Some(character) = self.next() else {
            return Err(RuntimeError::InvalidArgument(
                "正则表达式意外结束".to_owned(),
            ));
        };
        match character {
            '^' => Ok(RegexExpr::Start),
            '$' => Ok(RegexExpr::End),
            '.' => Ok(RegexExpr::Any),
            '(' => {
                self.groups += 1;
                let group = self.groups;
                let inner = self.parse_alternation(true)?;
                if self.next() != Some(')') {
                    return Err(RuntimeError::InvalidArgument(
                        "正则表达式缺少右括号".to_owned(),
                    ));
                }
                Ok(RegexExpr::Group(group, Box::new(inner)))
            }
            '[' => self.parse_class(),
            '\\' => {
                let escaped = self.next().ok_or_else(|| {
                    RuntimeError::InvalidArgument("正则表达式转义不完整".to_owned())
                })?;
                Ok(match escaped {
                    'd' => RegexExpr::Class {
                        negated: false,
                        singles: Vec::new(),
                        ranges: Vec::new(),
                        builtin: Some(BuiltinClass::Digit),
                    },
                    'w' => RegexExpr::Class {
                        negated: false,
                        singles: Vec::new(),
                        ranges: Vec::new(),
                        builtin: Some(BuiltinClass::Word),
                    },
                    's' => RegexExpr::Class {
                        negated: false,
                        singles: Vec::new(),
                        ranges: Vec::new(),
                        builtin: Some(BuiltinClass::Space),
                    },
                    other => RegexExpr::Literal(other),
                })
            }
            '*' | '+' | '?' => Err(RuntimeError::InvalidArgument(
                "正则量词缺少前导表达式".to_owned(),
            )),
            other => Ok(RegexExpr::Literal(other)),
        }
    }

    fn parse_class(&mut self) -> Result<RegexExpr, RuntimeError> {
        let negated = if self.peek() == Some('^') {
            self.position += 1;
            true
        } else {
            false
        };
        let mut singles = Vec::new();
        let mut ranges = Vec::new();
        let mut builtin = None;
        let mut closed = false;
        while let Some(character) = self.next() {
            if character == ']' {
                closed = true;
                break;
            }
            let value = if character == '\\' {
                let escaped = self
                    .next()
                    .ok_or_else(|| RuntimeError::InvalidArgument("字符类转义不完整".to_owned()))?;
                match escaped {
                    'd' => {
                        builtin = Some(BuiltinClass::Digit);
                        continue;
                    }
                    'w' => {
                        builtin = Some(BuiltinClass::Word);
                        continue;
                    }
                    's' => {
                        builtin = Some(BuiltinClass::Space);
                        continue;
                    }
                    other => other,
                }
            } else {
                character
            };
            if self.peek() == Some('-')
                && self
                    .chars
                    .get(self.position + 1)
                    .is_some_and(|end| *end != ']')
            {
                self.position += 2;
                let Some(end) = self.chars.get(self.position - 1).copied() else {
                    return Err(RuntimeError::InvalidArgument("字符范围不完整".to_owned()));
                };
                if value > end {
                    return Err(RuntimeError::InvalidArgument(
                        "字符范围起止顺序无效".to_owned(),
                    ));
                }
                ranges.push((value, end));
            } else {
                singles.push(value);
            }
        }
        if !closed {
            return Err(RuntimeError::InvalidArgument(
                "正则字符类缺少右方括号".to_owned(),
            ));
        }
        if singles.is_empty() && ranges.is_empty() && builtin.is_none() {
            return Err(RuntimeError::InvalidArgument(
                "正则字符类不能为空".to_owned(),
            ));
        }
        Ok(RegexExpr::Class {
            negated,
            singles,
            ranges,
            builtin,
        })
    }

    fn parse_quantifier(&mut self, atom: RegexExpr) -> Result<RegexExpr, RuntimeError> {
        let (min, max) = match self.peek() {
            Some('*') => {
                self.position += 1;
                (0, None)
            }
            Some('+') => {
                self.position += 1;
                (1, None)
            }
            Some('?') => {
                self.position += 1;
                (0, Some(1))
            }
            _ => return Ok(atom),
        };
        if matches!(self.peek(), Some('*' | '+' | '?')) {
            return Err(RuntimeError::InvalidArgument(
                "正则表达式包含连续量词".to_owned(),
            ));
        }
        Ok(RegexExpr::Repeat {
            inner: Box::new(atom),
            min,
            max,
        })
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.position).copied()
    }

    fn next(&mut self) -> Option<char> {
        let value = self.peek()?;
        self.position += 1;
        Some(value)
    }
}

type CaptureState = Vec<Option<(usize, usize)>>;
type MatchState = (usize, CaptureState);

fn match_expr(
    expr: &RegexExpr,
    chars: &[char],
    position: usize,
    captures: CaptureState,
) -> Vec<MatchState> {
    match expr {
        RegexExpr::Empty => vec![(position, captures)],
        RegexExpr::Literal(expected) => chars
            .get(position)
            .filter(|actual| *actual == expected)
            .map(|_| vec![(position + 1, captures)])
            .unwrap_or_default(),
        RegexExpr::Any => chars
            .get(position)
            .filter(|actual| **actual != '\n')
            .map(|_| vec![(position + 1, captures)])
            .unwrap_or_default(),
        RegexExpr::Class {
            negated,
            singles,
            ranges,
            builtin,
        } => chars
            .get(position)
            .filter(|actual| {
                let actual = **actual;
                let matched = singles.contains(&actual)
                    || ranges
                        .iter()
                        .any(|(start, end)| actual >= *start && actual <= *end)
                    || builtin.is_some_and(|builtin| match builtin {
                        BuiltinClass::Digit => actual.is_ascii_digit(),
                        BuiltinClass::Word => actual.is_alphanumeric() || actual == '_',
                        BuiltinClass::Space => actual.is_whitespace(),
                    });
                matched != *negated
            })
            .map(|_| vec![(position + 1, captures)])
            .unwrap_or_default(),
        RegexExpr::Start => (position == 0)
            .then_some(vec![(position, captures)])
            .unwrap_or_default(),
        RegexExpr::End => (position == chars.len())
            .then_some(vec![(position, captures)])
            .unwrap_or_default(),
        RegexExpr::Group(index, inner) => {
            let start = position;
            match_expr(inner, chars, position, captures)
                .into_iter()
                .map(|(end, mut captures)| {
                    captures[*index] = Some((start, end));
                    (end, captures)
                })
                .collect()
        }
        RegexExpr::Sequence(nodes) => {
            let mut states = vec![(position, captures)];
            for node in nodes {
                let mut next = Vec::new();
                for (position, captures) in states {
                    next.extend(match_expr(node, chars, position, captures));
                    if next.len() >= 4_096 {
                        break;
                    }
                }
                states = next;
                if states.is_empty() {
                    break;
                }
            }
            states
        }
        RegexExpr::Alternation(branches) => {
            let mut states = Vec::new();
            for branch in branches {
                states.extend(match_expr(branch, chars, position, captures.clone()));
                if states.len() >= 4_096 {
                    break;
                }
            }
            states
        }
        RegexExpr::Repeat { inner, min, max } => {
            let maximum = max.unwrap_or_else(|| chars.len().saturating_add(1).max(*min));
            let mut results = Vec::new();
            let mut current = vec![(position, captures, 0_usize)];
            while let Some((current_position, current_captures, count)) = current.pop() {
                if count >= *min {
                    results.push((current_position, current_captures.clone()));
                    if results.len() >= 4_096 {
                        break;
                    }
                }
                if count >= maximum {
                    continue;
                }
                for (next_position, next_captures) in
                    match_expr(inner, chars, current_position, current_captures.clone())
                {
                    if next_position == current_position {
                        if count + 1 >= *min {
                            results.push((next_position, next_captures));
                        }
                    } else {
                        current.push((next_position, next_captures, count + 1));
                    }
                    if current.len() + results.len() >= 4_096 {
                        break;
                    }
                }
            }
            results
        }
    }
}

fn expand_regex_replacement(
    replacement: &str,
    captures: &[String],
) -> Result<String, RuntimeError> {
    let chars = replacement.chars().collect::<Vec<_>>();
    let mut output = String::new();
    let mut position = 0;
    while position < chars.len() {
        let character = chars[position];
        if matches!(character, '$' | '\\') && position + 1 < chars.len() {
            let next = chars[position + 1];
            if character == '$' && next == '$' {
                output.push('$');
                position += 2;
                continue;
            }
            if next.is_ascii_digit() {
                let mut end = position + 1;
                while end < chars.len() && chars[end].is_ascii_digit() {
                    end += 1;
                }
                let digits = chars[position + 1..end].iter().collect::<String>();
                let index = digits.parse::<usize>().map_err(|_| {
                    RuntimeError::InvalidArgument("正则替换中的捕获组编号无效".to_owned())
                })?;
                let capture = captures.get(index).ok_or_else(|| {
                    RuntimeError::InvalidArgument(format!("正则替换引用了不存在的捕获组 {index}"))
                })?;
                output.push_str(capture);
                position = end;
                continue;
            }
        }
        output.push(character);
        position += 1;
    }
    Ok(output)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDownloadRequest {
    pub url: String,
    pub directory: String,
    pub filename: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDownloadOutcome {
    pub url: String,
    pub remote_path: String,
}

pub fn validate_remote_download_url(url: &str) -> Result<String, RuntimeError> {
    let url = url.trim();
    if url.is_empty() || url.chars().count() > MAX_REMOTE_URL_CHARS {
        return Err(RuntimeError::InvalidArgument(
            "下载 URL 为空或过长".to_owned(),
        ));
    }
    if url
        .chars()
        .any(|character| character.is_control() || character.is_whitespace() || character == '\\')
    {
        return Err(RuntimeError::InvalidArgument(
            "下载 URL 包含非法字符".to_owned(),
        ));
    }
    let remainder = if url
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
    {
        &url[8..]
    } else if url
        .get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("http://"))
    {
        &url[7..]
    } else {
        return Err(RuntimeError::InvalidArgument(
            "远程下载仅支持 HTTP 和 HTTPS".to_owned(),
        ));
    };
    let authority = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err(RuntimeError::InvalidArgument(
            "下载 URL 缺少主机或包含内嵌凭据".to_owned(),
        ));
    }
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split_once(']')
            .map(|(host, _)| host)
            .filter(|host| !host.is_empty())
            .ok_or_else(|| RuntimeError::InvalidArgument("下载 URL 的 IPv6 地址无效".to_owned()))?
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    if host.is_empty() || host.starts_with('-') {
        return Err(RuntimeError::InvalidArgument(
            "下载 URL 的主机名无效".to_owned(),
        ));
    }
    Ok(url.to_owned())
}

pub fn build_remote_download_command(
    request: &RemoteDownloadRequest,
) -> Result<String, RuntimeError> {
    let url = validate_remote_download_url(&request.url)?;
    let directory = validate_remote_absolute_path(&request.directory)?;
    let filename = if request.filename.trim().is_empty() {
        derive_download_filename(&url)
    } else {
        validate_remote_name(&request.filename)?;
        request.filename.clone()
    };
    let target = join_remote_path(&directory, &filename);
    let part = format!("{target}.orbitdesk-download.part");
    let mut command = String::from("set -eu\numask 077\n");
    command.push_str(&format!(
        "[ -d {directory} ] || {{ echo '下载目录不存在' >&2; exit 17; }}\n",
        directory = shell_quote(&directory)
    ));
    command.push_str(&format!(
        "target={}; part={}\n",
        shell_quote(&target),
        shell_quote(&part)
    ));
    command.push_str(
        "if [ -e \"$target\" ] || [ -L \"$target\" ]; then echo '下载目标已存在' >&2; exit 18; fi\n",
    );
    command.push_str(
        "if [ -e \"$part\" ] || [ -L \"$part\" ]; then echo '临时下载文件已存在' >&2; exit 19; fi\n",
    );
    command.push_str("trap 'rm -f \"$part\"' EXIT HUP INT TERM\n");
    command.push_str("if command -v curl >/dev/null 2>&1; then\n");
    command.push_str(&format!(
        "  curl --fail --location --globoff --proto '=http,https' --proto-redir '=http,https' --max-redirs 5 --connect-timeout 15 --max-time 600 --max-filesize {MAX_ARCHIVE_BYTES} --output \"$part\" -- {}\n",
        shell_quote(&url)
    ));
    command.push_str("elif command -v wget >/dev/null 2>&1; then\n");
    command.push_str(&format!(
        "  wget -q --max-redirect=5 --timeout=15 --tries=1 -O \"$part\" {}\n",
        shell_quote(&url)
    ));
    command.push_str("else\n  echo '远端缺少 curl 或 wget' >&2; exit 127\nfi\n");
    command.push_str(&format!(
        "size=$(wc -c < \"$part\" | tr -d ' ')\n[ \"$size\" -le {MAX_ARCHIVE_BYTES} ] || {{ echo '下载文件超过 2 GiB 上限' >&2; exit 20; }}\n"
    ));
    command.push_str("mv \"$part\" \"$target\"\ntrap - EXIT HUP INT TERM\n");
    Ok(command)
}

pub async fn download_remote_url(
    machine: &Machine,
    known_hosts_file: &Path,
    request: RemoteDownloadRequest,
    cancel: CancellationToken,
) -> Result<RemoteDownloadOutcome, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    download_remote_url_with_config(&config, request, cancel).await
}

pub async fn download_remote_url_with_config(
    config: &SshConfig,
    request: RemoteDownloadRequest,
    cancel: CancellationToken,
) -> Result<RemoteDownloadOutcome, RuntimeError> {
    let command = build_remote_download_command(&request)?;
    let url = validate_remote_download_url(&request.url)?;
    let directory = validate_remote_absolute_path(&request.directory)?;
    let filename = if request.filename.trim().is_empty() {
        derive_download_filename(&url)
    } else {
        validate_remote_name(&request.filename)?;
        request.filename.clone()
    };
    let remote_path = join_remote_path(&directory, &filename);
    run_remote_command_with_config(
        config,
        &command,
        64 * 1024,
        Duration::from_secs(610),
        cancel,
    )
    .await?;
    Ok(RemoteDownloadOutcome { url, remote_path })
}

pub fn download_remote_url_blocking(
    machine: &Machine,
    known_hosts_file: &Path,
    request: RemoteDownloadRequest,
) -> Result<RemoteDownloadOutcome, RuntimeError> {
    browser_runtime()?.block_on(download_remote_url(
        machine,
        known_hosts_file,
        request,
        CancellationToken::new(),
    ))
}

fn derive_download_filename(url: &str) -> String {
    let path = url
        .split_once("://")
        .map(|(_, remainder)| remainder)
        .unwrap_or(url)
        .split(['?', '#'])
        .next()
        .unwrap_or("download")
        .split(['/', '?', '#'])
        .skip(1)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let path = path.last().copied().unwrap_or("download");
    let sanitized = path
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    let sanitized = sanitized.trim_matches('.').trim();
    if sanitized.is_empty() {
        "download".to_owned()
    } else {
        truncate_utf8_bytes(sanitized, 128).to_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    Tar,
    TarGz,
}

impl ArchiveFormat {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Zip => "ZIP",
            Self::Tar => "TAR",
            Self::TarGz => "TAR.GZ",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveCompressRequest {
    pub working_directory: String,
    pub entries: Vec<String>,
    pub archive_path: String,
    pub format: ArchiveFormat,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveExtractRequest {
    pub archive_path: String,
    pub destination_directory: String,
    pub format: ArchiveFormat,
}

pub fn build_archive_compress_command(
    request: &ArchiveCompressRequest,
) -> Result<String, RuntimeError> {
    let working_directory = validate_remote_absolute_path(&request.working_directory)?;
    let archive_path = validate_remote_archive_path(&request.archive_path)?;
    if request.entries.is_empty() || request.entries.len() > MAX_ARCHIVE_MEMBERS {
        return Err(RuntimeError::InvalidArgument(format!(
            "压缩条目数量必须在 1–{MAX_ARCHIVE_MEMBERS} 之间"
        )));
    }
    let mut unique = HashSet::new();
    let mut full_entries = Vec::new();
    for entry in &request.entries {
        validate_remote_name(entry)?;
        if !unique.insert(entry.as_str()) {
            return Err(RuntimeError::InvalidArgument(format!(
                "压缩列表包含重复条目: {entry}"
            )));
        }
        let full = join_remote_path(&working_directory, entry);
        if archive_path == full || archive_path.starts_with(&format!("{full}/")) {
            return Err(RuntimeError::InvalidArgument(
                "压缩包不能写入正在压缩的目录内".to_owned(),
            ));
        }
        full_entries.push(full);
    }
    let parent = remote_parent(&archive_path);
    if parent == "/" && archive_path == "/" {
        return Err(RuntimeError::InvalidArgument("压缩包路径无效".to_owned()));
    }
    let part = format!("{archive_path}.orbitdesk-archive.part");
    if archive_path == part {
        return Err(RuntimeError::InvalidArgument(
            "压缩包临时路径无效".to_owned(),
        ));
    }
    let quoted_entries = request
        .entries
        .iter()
        .map(|entry| shell_quote(&format!("./{entry}")))
        .collect::<Vec<_>>()
        .join(" ");
    let mut command = String::from("set -eu\numask 077\n");
    command.push_str(&format!(
        "archive={}; part={}\n",
        shell_quote(&archive_path),
        shell_quote(&part)
    ));
    command.push_str(&format!(
        "[ -d {} ] || {{ echo '压缩工作目录不存在' >&2; exit 17; }}\n",
        shell_quote(&working_directory)
    ));
    command.push_str(&format!(
        "[ -d {} ] || {{ echo '压缩包目录不存在' >&2; exit 18; }}\n",
        shell_quote(&parent)
    ));
    command.push_str(
        "if [ -e \"$archive\" ] || [ -L \"$archive\" ]; then echo '压缩包目标已存在' >&2; exit 19; fi\n",
    );
    command.push_str(
        "if [ -e \"$part\" ] || [ -L \"$part\" ]; then echo '压缩临时文件已存在' >&2; exit 20; fi\n",
    );
    for entry in &full_entries {
        let quoted = shell_quote(entry);
        command.push_str(&format!(
            "if [ ! -e {quoted} ] && [ ! -L {quoted} ]; then echo '压缩条目不存在: {}' >&2; exit 21; fi\n",
            shell_escape_echo(entry)
        ));
    }
    command.push_str("trap 'rm -f \"$part\"' EXIT HUP INT TERM\n");
    match request.format {
        ArchiveFormat::Zip => {
            command.push_str(
                "command -v zip >/dev/null 2>&1 || { echo '远端缺少 zip' >&2; exit 127; }\n",
            );
            command.push_str(&format!(
                "( cd {} && zip -r -q -y \"$part\" {} ) || exit $?\n",
                shell_quote(&working_directory),
                quoted_entries
            ));
        }
        ArchiveFormat::Tar | ArchiveFormat::TarGz => {
            command.push_str(
                "command -v tar >/dev/null 2>&1 || { echo '远端缺少 tar' >&2; exit 127; }\n",
            );
            let flags = if request.format == ArchiveFormat::TarGz {
                "-czf"
            } else {
                "-cf"
            };
            command.push_str(&format!(
                "( cd {} && tar {flags} \"$part\" {} ) || exit $?\n",
                shell_quote(&working_directory),
                quoted_entries
            ));
        }
    }
    command.push_str("mv \"$part\" \"$archive\"\ntrap - EXIT HUP INT TERM\n");
    Ok(command)
}

pub async fn compress_remote_archive(
    machine: &Machine,
    known_hosts_file: &Path,
    request: ArchiveCompressRequest,
    cancel: CancellationToken,
) -> Result<String, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    compress_remote_archive_with_config(&config, request, cancel).await
}

pub async fn compress_remote_archive_with_config(
    config: &SshConfig,
    request: ArchiveCompressRequest,
    cancel: CancellationToken,
) -> Result<String, RuntimeError> {
    let archive_path = validate_remote_archive_path(&request.archive_path)?;
    let command = build_archive_compress_command(&request)?;
    run_remote_command_with_config(
        config,
        &command,
        64 * 1024,
        Duration::from_secs(300),
        cancel,
    )
    .await?;
    Ok(archive_path)
}

pub fn compress_remote_archive_blocking(
    machine: &Machine,
    known_hosts_file: &Path,
    request: ArchiveCompressRequest,
) -> Result<String, RuntimeError> {
    browser_runtime()?.block_on(compress_remote_archive(
        machine,
        known_hosts_file,
        request,
        CancellationToken::new(),
    ))
}

pub fn build_archive_list_command(
    format: ArchiveFormat,
    archive_path: &str,
) -> Result<String, RuntimeError> {
    let archive_path = validate_remote_archive_path(archive_path)?;
    let command = match format {
        ArchiveFormat::Zip => {
            format!("unzip -Z -1 {}", shell_quote(&archive_path))
        }
        ArchiveFormat::Tar | ArchiveFormat::TarGz => {
            format!("tar -tf {}", shell_quote(&archive_path))
        }
    };
    Ok(command)
}

pub fn build_archive_metadata_command(
    format: ArchiveFormat,
    archive_path: &str,
) -> Result<String, RuntimeError> {
    let archive_path = validate_remote_archive_path(archive_path)?;
    let command = match format {
        ArchiveFormat::Zip => format!("zipinfo -l {}", shell_quote(&archive_path)),
        ArchiveFormat::Tar | ArchiveFormat::TarGz => {
            format!("tar -tvf {}", shell_quote(&archive_path))
        }
    };
    Ok(command)
}

pub fn validate_archive_members(
    names_output: &[u8],
    metadata_output: &[u8],
    format: ArchiveFormat,
) -> Result<Vec<String>, RuntimeError> {
    let names = std::str::from_utf8(names_output)
        .map_err(|_| RuntimeError::InvalidArgument("压缩包成员名不是 UTF-8".to_owned()))?;
    let metadata = std::str::from_utf8(metadata_output)
        .map_err(|_| RuntimeError::InvalidArgument("压缩包元数据不是 UTF-8".to_owned()))?;
    let names = listing_lines(names);
    if names.len() > MAX_ARCHIVE_MEMBERS {
        return Err(RuntimeError::InvalidArgument(format!(
            "压缩包成员超过 {MAX_ARCHIVE_MEMBERS} 个"
        )));
    }
    let metadata_entries = archive_metadata_entries(metadata, format)?;
    if names.len() != metadata_entries.len() {
        return Err(RuntimeError::InvalidArgument(
            "压缩包成员列表与元数据数量不一致".to_owned(),
        ));
    }
    for kind in metadata_entries {
        let allowed = match format {
            ArchiveFormat::Zip => matches!(kind, '-' | 'd' | '?'),
            ArchiveFormat::Tar | ArchiveFormat::TarGz => matches!(kind, '-' | 'd'),
        };
        if !allowed {
            return Err(RuntimeError::InvalidArgument(
                "压缩包包含符号链接、硬链接或特殊文件".to_owned(),
            ));
        }
    }
    let mut seen = BTreeSet::new();
    let mut normalized_names = Vec::with_capacity(names.len());
    for name in &names {
        if name.is_empty()
            || name.starts_with('/')
            || name.contains('\\')
            || name.chars().any(control_char)
        {
            return Err(RuntimeError::InvalidArgument(format!(
                "压缩包包含不安全成员路径: {name}"
            )));
        }
        let mut normalized = name.trim_end_matches('/');
        if normalized.is_empty() {
            return Err(RuntimeError::InvalidArgument(
                "压缩包成员路径为空".to_owned(),
            ));
        }
        while let Some(stripped) = normalized.strip_prefix("./") {
            normalized = stripped;
        }
        if normalized.is_empty() {
            return Err(RuntimeError::InvalidArgument(
                "压缩包成员路径为空".to_owned(),
            ));
        }
        let parts = normalized.split('/').collect::<Vec<_>>();
        if parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
        {
            return Err(RuntimeError::InvalidArgument(format!(
                "压缩包包含路径穿越成员: {name}"
            )));
        }
        let normalized = parts.join("/");
        if !seen.insert(normalized.clone()) {
            return Err(RuntimeError::InvalidArgument(format!(
                "压缩包包含重复成员: {name}"
            )));
        }
        normalized_names.push(normalized);
    }
    Ok(normalized_names)
}

pub fn build_archive_extract_command(
    request: &ArchiveExtractRequest,
) -> Result<String, RuntimeError> {
    let archive_path = validate_remote_archive_path(&request.archive_path)?;
    let destination = validate_remote_archive_path(&request.destination_directory)?;
    let parent = remote_parent(&destination);
    let part = format!("{destination}.orbitdesk-extract.part");
    let mut command = String::from("set -eu\numask 077\n");
    command.push_str(&format!(
        "archive={}; destination={}; part={}\n",
        shell_quote(&archive_path),
        shell_quote(&destination),
        shell_quote(&part)
    ));
    command.push_str("[ -f \"$archive\" ] || { echo '压缩包不存在' >&2; exit 17; }\n");
    command.push_str(&format!(
        "[ -d {} ] || {{ echo '解压目标父目录不存在' >&2; exit 18; }}\n",
        shell_quote(&parent)
    ));
    command.push_str(
        "if [ -e \"$destination\" ] || [ -L \"$destination\" ]; then echo '解压目标已存在' >&2; exit 19; fi\n",
    );
    command.push_str(
        "if [ -e \"$part\" ] || [ -L \"$part\" ]; then echo '解压临时目录已存在' >&2; exit 20; fi\n",
    );
    command.push_str("trap 'rm -rf \"$part\"' EXIT HUP INT TERM\nmkdir \"$part\"\n");
    match request.format {
        ArchiveFormat::Zip => {
            command.push_str(
                "command -v unzip >/dev/null 2>&1 || { echo '远端缺少 unzip' >&2; exit 127; }\n",
            );
            command.push_str("unzip -q \"$archive\" -d \"$part\"\n");
        }
        ArchiveFormat::Tar | ArchiveFormat::TarGz => {
            command.push_str(
                "command -v tar >/dev/null 2>&1 || { echo '远端缺少 tar' >&2; exit 127; }\n",
            );
            command.push_str("tar -xf \"$archive\" -C \"$part\"\n");
        }
    }
    command.push_str("mv \"$part\" \"$destination\"\ntrap - EXIT HUP INT TERM\n");
    Ok(command)
}

pub async fn inspect_remote_archive(
    machine: &Machine,
    known_hosts_file: &Path,
    archive_path: &str,
    format: ArchiveFormat,
    cancel: CancellationToken,
) -> Result<Vec<String>, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    inspect_remote_archive_with_config(&config, archive_path, format, cancel).await
}

pub async fn inspect_remote_archive_with_config(
    config: &SshConfig,
    archive_path: &str,
    format: ArchiveFormat,
    cancel: CancellationToken,
) -> Result<Vec<String>, RuntimeError> {
    let archive_path = validate_remote_archive_path(archive_path)?;
    let connection = SshConnection::connect(config, cancel.clone()).await?;
    let outcome = async {
        check_remote_archive_size(&connection, &archive_path, cancel.clone()).await?;
        let names = run_command_on_connection(
            &connection,
            &build_archive_list_command(format, &archive_path)?,
            MAX_ARCHIVE_LIST_BYTES,
            Duration::from_secs(120),
            cancel.clone(),
        )
        .await?;
        let metadata = run_command_on_connection(
            &connection,
            &build_archive_metadata_command(format, &archive_path)?,
            MAX_ARCHIVE_LIST_BYTES,
            Duration::from_secs(120),
            cancel.clone(),
        )
        .await?;
        validate_archive_members(&names, &metadata, format)
    }
    .await;
    let _ = connection.close().await;
    outcome
}

pub fn inspect_remote_archive_blocking(
    machine: &Machine,
    known_hosts_file: &Path,
    archive_path: &str,
    format: ArchiveFormat,
) -> Result<Vec<String>, RuntimeError> {
    browser_runtime()?.block_on(inspect_remote_archive(
        machine,
        known_hosts_file,
        archive_path,
        format,
        CancellationToken::new(),
    ))
}

pub async fn extract_remote_archive(
    machine: &Machine,
    known_hosts_file: &Path,
    request: ArchiveExtractRequest,
    cancel: CancellationToken,
) -> Result<usize, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    extract_remote_archive_with_config(&config, request, cancel).await
}

pub async fn extract_remote_archive_with_config(
    config: &SshConfig,
    request: ArchiveExtractRequest,
    cancel: CancellationToken,
) -> Result<usize, RuntimeError> {
    let archive_path = validate_remote_archive_path(&request.archive_path)?;
    validate_remote_archive_path(&request.destination_directory)?;
    let connection = SshConnection::connect(config, cancel.clone()).await?;
    let outcome = async {
        check_remote_archive_size(&connection, &archive_path, cancel.clone()).await?;
        let names_output = run_command_on_connection(
            &connection,
            &build_archive_list_command(request.format, &archive_path)?,
            MAX_ARCHIVE_LIST_BYTES,
            Duration::from_secs(120),
            cancel.clone(),
        )
        .await?;
        let metadata_output = run_command_on_connection(
            &connection,
            &build_archive_metadata_command(request.format, &archive_path)?,
            MAX_ARCHIVE_LIST_BYTES,
            Duration::from_secs(120),
            cancel.clone(),
        )
        .await?;
        let members = validate_archive_members(&names_output, &metadata_output, request.format)?;
        let command = build_archive_extract_command(&request)?;
        run_command_on_connection(
            &connection,
            &command,
            64 * 1024,
            Duration::from_secs(300),
            cancel.clone(),
        )
        .await?;
        Ok(members.len())
    }
    .await;
    let _ = connection.close().await;
    outcome
}

pub fn extract_remote_archive_blocking(
    machine: &Machine,
    known_hosts_file: &Path,
    request: ArchiveExtractRequest,
) -> Result<usize, RuntimeError> {
    browser_runtime()?.block_on(extract_remote_archive(
        machine,
        known_hosts_file,
        request,
        CancellationToken::new(),
    ))
}

fn listing_lines(output: &str) -> Vec<&str> {
    let trimmed = output.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return Vec::new();
    }
    trimmed
        .split('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect::<Vec<_>>()
}

fn archive_metadata_entries(
    metadata: &str,
    format: ArchiveFormat,
) -> Result<Vec<char>, RuntimeError> {
    match format {
        ArchiveFormat::Tar | ArchiveFormat::TarGz => {
            let mut kinds = Vec::new();
            for line in listing_lines(metadata) {
                let Some(kind) = line.chars().next() else {
                    return Err(RuntimeError::InvalidArgument(
                        "压缩包元数据包含空行".to_owned(),
                    ));
                };
                kinds.push(kind);
            }
            Ok(kinds)
        }
        ArchiveFormat::Zip => {
            let mut kinds = Vec::new();
            for line in listing_lines(metadata) {
                if let Some(kind) = zip_metadata_kind(line) {
                    kinds.push(kind);
                }
            }
            Ok(kinds)
        }
    }
}

fn zip_metadata_kind(line: &str) -> Option<char> {
    let mut chars = line.chars();
    let kind = chars.next()?;
    let permissions = chars.by_ref().take(9).collect::<Vec<_>>();
    if permissions.len() != 9
        || !permissions
            .iter()
            .all(|value| matches!(value, 'r' | 'w' | 'x' | 'X' | 's' | 'S' | 't' | 'T' | '-'))
    {
        return None;
    }
    Some(kind)
}

async fn check_remote_archive_size(
    connection: &SshConnection,
    archive_path: &str,
    cancel: CancellationToken,
) -> Result<(), RuntimeError> {
    let command = format!("wc -c < {}", shell_quote(archive_path));
    let output =
        run_command_on_connection(connection, &command, 128, Duration::from_secs(30), cancel)
            .await?;
    let size = std::str::from_utf8(&output)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .ok_or_else(|| RuntimeError::InvalidArgument("无法读取压缩包大小".to_owned()))?;
    if size > MAX_ARCHIVE_BYTES {
        return Err(RuntimeError::InvalidArgument(
            "压缩包超过 2 GiB 上限".to_owned(),
        ));
    }
    Ok(())
}

async fn run_remote_command_with_config(
    config: &SshConfig,
    command: &str,
    max_output_bytes: usize,
    timeout: Duration,
    cancel: CancellationToken,
) -> Result<Vec<u8>, RuntimeError> {
    let connection = SshConnection::connect(config, cancel.clone()).await?;
    let outcome =
        run_command_on_connection(&connection, command, max_output_bytes, timeout, cancel).await;
    let _ = connection.close().await;
    outcome
}

async fn run_command_on_connection(
    connection: &SshConnection,
    command: &str,
    max_output_bytes: usize,
    timeout: Duration,
    cancel: CancellationToken,
) -> Result<Vec<u8>, RuntimeError> {
    let output = match tokio::time::timeout(
        timeout,
        connection.run_command(command, cancel, max_output_bytes),
    )
    .await
    {
        Ok(result) => result?,
        Err(_) => {
            return Err(RuntimeError::InvalidArgument("远端文件操作超时".to_owned()));
        }
    };
    if output.exit_status != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(RuntimeError::InvalidArgument(if detail.is_empty() {
            format!("远端命令失败，退出状态: {:?}", output.exit_status)
        } else {
            detail
        }));
    }
    Ok(output.stdout)
}

fn validate_remote_absolute_path(path: &str) -> Result<String, RuntimeError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(RuntimeError::InvalidArgument("远端路径不能为空".to_owned()));
    }
    if !trimmed.starts_with('/') {
        return Err(RuntimeError::InvalidArgument(
            "远端路径必须是绝对路径".to_owned(),
        ));
    }
    if trimmed.chars().any(control_char) || trimmed.contains('\\') {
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
    Ok(if parts.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", parts.join("/"))
    })
}

fn validate_remote_archive_path(path: &str) -> Result<String, RuntimeError> {
    let path = validate_remote_absolute_path(path)?;
    if path == "/" {
        return Err(RuntimeError::InvalidArgument(
            "压缩包或解压目录不能是根目录".to_owned(),
        ));
    }
    Ok(path)
}

fn validate_remote_name(name: &str) -> Result<(), RuntimeError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed != name
        || name.contains(['/', '\\'])
        || name.chars().any(control_char)
        || name.len() > MAX_FILENAME_BYTES
    {
        return Err(RuntimeError::InvalidArgument(format!("文件名无效: {name}")));
    }
    Ok(())
}

fn remote_file_name(path: &str) -> Result<String, RuntimeError> {
    let normalized = validate_remote_absolute_path(path)?;
    normalized
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| RuntimeError::InvalidArgument("远端路径缺少文件名".to_owned()))
}

fn remote_parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_owned();
    }
    match trimmed.rsplit_once('/') {
        Some(("", _)) | None => "/".to_owned(),
        Some((parent, _)) => parent.to_owned(),
    }
}

fn join_remote_path(root: &str, name: &str) -> String {
    if root == "/" {
        format!("/{name}")
    } else {
        format!("{root}/{name}")
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn shell_escape_echo(value: &str) -> String {
    value.replace('\'', "'\"'\"'")
}

fn control_char(character: char) -> bool {
    character.is_control()
}

fn truncate_utf8_bytes(value: &str, maximum: usize) -> &str {
    if value.len() <= maximum {
        return value;
    }
    let mut end = maximum;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn search_command_quote_root_and_parse_filters() {
        let root = "/srv/it's app";
        let mut query = RemoteSearchQuery::new(root);
        query.keyword = "log".to_owned();
        query.kind = Some(RemoteSearchEntryKind::File);
        query.min_size = Some(10);
        query.max_size = Some(100);
        query.modified_after_epoch = Some(90);
        query.modified_before_epoch = Some(110);
        let command = build_remote_search_command(&query).expect("command");
        assert!(command.contains("'/srv/it'\"'\"'s app'"));
        assert!(command.contains("-maxdepth 16"));
        assert!(command.contains("-printf"));

        let output = b"logs/a.log\x00f\x0010\x00100.250000\x00logs/dir\x00d\x0020\x00100.000000\x00data/b.txt\x00f\x0020\x00100.000000\x00";
        let entries = parse_remote_search_output(&query, output).expect("parse");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].relative_path, "logs/a.log");
        assert_eq!(entries[0].path, "/srv/it's app/logs/a.log");
        assert_eq!(entries[0].kind, RemoteSearchEntryKind::File);
        assert_eq!(entries[0].size, 10);
        assert_eq!(entries[0].modified_epoch, 100);
    }

    #[test]
    fn search_rejects_injection_and_truncated_output() {
        let invalid = RemoteSearchQuery {
            root: "relative".to_owned(),
            ..RemoteSearchQuery::new("/")
        };
        assert!(build_remote_search_command(&invalid).is_err());

        let mut query = RemoteSearchQuery::new("/srv");
        assert!(parse_remote_search_output(&query, b"file\x00f\x001\x00").is_err());
        query.max_depth = 0;
        assert!(build_remote_search_command(&query).is_err());
    }

    #[test]
    fn search_export_escapes_json_and_csv() {
        let entry = RemoteSearchEntry {
            relative_path: "a,\"b\".txt".to_owned(),
            path: "/srv/a,\"b\".txt".to_owned(),
            kind: RemoteSearchEntryKind::File,
            size: 42,
            modified_epoch: 123,
        };
        let json = export_search_json(std::slice::from_ref(&entry)).expect("json");
        let parsed: Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(parsed[0]["relative_path"], "a,\"b\".txt");
        let csv = export_search_csv(&[entry]);
        assert!(csv.contains("\"a,\"\"b\"\".txt\""));
        assert!(csv.contains(",file,42,123\n"));
    }

    #[test]
    fn batch_rename_supports_regex_captures_and_numbering() {
        let names = vec!["IMG_001.JPG".to_owned(), "IMG_002.JPG".to_owned()];
        let rule = BatchRenameRule {
            regex: true,
            find: r"^IMG_(\d+)\.JPG$".to_owned(),
            replace: "photo-$1-{n}".to_owned(),
            prefix: "out-{n}-".to_owned(),
            suffix: "-{name}".to_owned(),
            start_number: 7,
            number_width: 2,
            ..BatchRenameRule::default()
        };
        let plan = plan_batch_rename("/srv/photos", &names, &rule).expect("plan");
        assert!(plan.is_valid());
        assert_eq!(
            plan.items[0].target,
            "/srv/photos/out-07-photo-001-07-IMG_001.JPG"
        );
        assert_eq!(
            plan.items[1].target,
            "/srv/photos/out-08-photo-002-08-IMG_002.JPG"
        );
        let command = build_batch_rename_command(&plan).expect("command");
        assert!(command.contains("[ ! -e '/srv/photos/IMG_001.JPG' ]"));
        assert!(command.contains("mv '/srv/photos/IMG_001.JPG'"));
    }

    #[test]
    fn batch_rename_detects_conflicts_and_invalid_replacement() {
        let names = vec!["a.txt".to_owned(), "b.txt".to_owned()];
        let rule = BatchRenameRule {
            find: "a.txt".to_owned(),
            replace: "b.txt".to_owned(),
            ..BatchRenameRule::default()
        };
        let plan = plan_batch_rename("/srv", &names, &rule).expect("plan");
        assert!(!plan.is_valid());
        assert!(
            plan.conflicts
                .iter()
                .any(|conflict| conflict.reason.contains("源文件"))
        );
        assert!(build_batch_rename_command(&plan).is_err());

        let bad = BatchRenameRule {
            regex: true,
            find: "(a)".to_owned(),
            replace: "$2".to_owned(),
            ..BatchRenameRule::default()
        };
        assert!(plan_batch_rename("/srv", &["a.txt".to_owned()], &bad).is_err());
        let escape = BatchRenameRule {
            prefix: "../".to_owned(),
            ..BatchRenameRule::default()
        };
        assert!(plan_batch_rename("/srv", &["a.txt".to_owned()], &escape).is_err());
    }

    #[test]
    fn regex_supports_groups_classes_and_alternation() {
        let regex = CompileRegex::compile(r"^(log|error)-([0-9]+)$").expect("regex");
        let replaced = regex.replace("error-42", "$1/$2", false).expect("replace");
        assert_eq!(replaced, "error/42");
        let regex = CompileRegex::compile(r"a+b?").expect("regex");
        assert_eq!(
            regex.replace("aaab-token", "X", false).expect("replace"),
            "X-token"
        );
        assert!(CompileRegex::compile("[z-a]").is_err());
    }

    #[test]
    fn remote_download_validates_url_and_builds_atomic_command() {
        assert_eq!(
            validate_remote_download_url("https://example.com/a.bin").expect("url"),
            "https://example.com/a.bin"
        );
        assert!(validate_remote_download_url("ftp://example.com/a.bin").is_err());
        assert!(validate_remote_download_url("https://user:pass@example.com/a").is_err());
        assert!(validate_remote_download_url("file:///etc/passwd").is_err());
        assert!(validate_remote_download_url("https://example.com/a b").is_err());

        let request = RemoteDownloadRequest {
            url: "https://example.com/it's.bin?download=1".to_owned(),
            directory: "/srv/downloads".to_owned(),
            filename: String::new(),
        };
        let command = build_remote_download_command(&request).expect("command");
        assert!(command.contains("target='/srv/downloads/it_s.bin'"));
        assert!(command.contains("--proto '=http,https'"));
        assert!(command.contains("--proto-redir '=http,https'"));
        assert!(command.contains("trap 'rm -f \"$part\"'"));
        assert!(command.contains("if [ -e \"$target\" ]"));

        let unsafe_name = RemoteDownloadRequest {
            url: "https://example.com/a".to_owned(),
            directory: "/srv".to_owned(),
            filename: "../escape".to_owned(),
        };
        assert!(build_remote_download_command(&unsafe_name).is_err());
    }

    #[test]
    fn archive_commands_quote_paths_and_refuse_overwrite_or_nesting() {
        let request = ArchiveCompressRequest {
            working_directory: "/srv/it's".to_owned(),
            entries: vec!["logs".to_owned(), "a b.txt".to_owned()],
            archive_path: "/srv/out/backup.tar.gz".to_owned(),
            format: ArchiveFormat::TarGz,
        };
        let command = build_archive_compress_command(&request).expect("command");
        assert!(command.contains("'/srv/it'\"'\"'s'"));
        assert!(command.contains("'./a b.txt'"));
        assert!(command.contains("tar -czf \"$part\""));
        assert!(command.contains("mv \"$part\" \"$archive\""));
        assert!(command.contains("if [ -e \"$archive\" ]"));

        let nested = ArchiveCompressRequest {
            archive_path: "/srv/it's/logs/backup.zip".to_owned(),
            format: ArchiveFormat::Zip,
            ..request
        };
        assert!(build_archive_compress_command(&nested).is_err());

        let extract = ArchiveExtractRequest {
            archive_path: "/srv/out/backup.tar.gz".to_owned(),
            destination_directory: "/srv/out/restored".to_owned(),
            format: ArchiveFormat::TarGz,
        };
        let command = build_archive_extract_command(&extract).expect("extract command");
        assert!(command.contains("destination='/srv/out/restored'"));
        assert!(command.contains("trap 'rm -rf \"$part\"'"));
        assert!(command.contains("tar -xf \"$archive\" -C \"$part\""));
        assert!(command.contains("if [ -e \"$destination\" ]"));
    }

    #[test]
    fn archive_member_validation_rejects_traversal_links_and_duplicates() {
        let names = b"./dir/file.txt\n./dir/sub/\n";
        let metadata = b"-rw-r--r-- 0/0 1 Jan 1 00:00 ./dir/file.txt\ndrwxr-xr-x 0/0 0 Jan 1 00:00 ./dir/sub/\n";
        let members =
            validate_archive_members(names, metadata, ArchiveFormat::Tar).expect("members");
        assert_eq!(members, vec!["dir/file.txt", "dir/sub"]);

        let traversal = b"../escape\n";
        let traversal_meta = b"-rw-r--r-- 0/0 1 Jan 1 00:00 ../escape\n";
        assert!(validate_archive_members(traversal, traversal_meta, ArchiveFormat::Tar).is_err());
        let link = b"link\n";
        let link_meta = b"lrwxrwxrwx 0/0 1 Jan 1 00:00 link\n";
        assert!(validate_archive_members(link, link_meta, ArchiveFormat::Tar).is_err());
        let duplicate = b"a\na\n";
        let duplicate_meta = b"-rw-r--r-- 0/0 1 Jan 1 00:00 a\n-rw-r--r-- 0/0 1 Jan 1 00:00 a\n";
        assert!(validate_archive_members(duplicate, duplicate_meta, ArchiveFormat::Tar).is_err());
        assert!(validate_archive_members(b"a\n", &[], ArchiveFormat::Tar).is_err());
    }

    #[test]
    fn zip_members_allow_unknown_regular_attribute_prefix() {
        let names = b"a.txt\n";
        let metadata = b"?rw-------  3.0 unx        2 tx        2 stor 27-Jan-01 20:53 a.txt\n";
        let members =
            validate_archive_members(names, metadata, ArchiveFormat::Zip).expect("members");
        assert_eq!(members, vec!["a.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn generated_archive_commands_round_trip_on_posix_shell() {
        let temp = tempfile::tempdir().expect("tempdir");
        let working = temp.path().join("it's workspace");
        fs::create_dir_all(working.join("logs/nested")).expect("create dirs");
        fs::write(working.join("logs/a.txt"), b"alpha").expect("file");
        fs::write(working.join("logs/nested/b.txt"), b"beta").expect("nested file");
        let archive = temp.path().join("backup archive.tar.gz");
        let request = ArchiveCompressRequest {
            working_directory: working.to_string_lossy().into_owned(),
            entries: vec!["logs".to_owned()],
            archive_path: archive.to_string_lossy().into_owned(),
            format: ArchiveFormat::TarGz,
        };
        let command = build_archive_compress_command(&request).expect("compress command");
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(&command)
            .output()
            .expect("run compress");
        assert!(
            output.status.success(),
            "compress stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(archive.is_file());

        let names = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(
                build_archive_list_command(ArchiveFormat::TarGz, &archive.to_string_lossy())
                    .expect("list"),
            )
            .output()
            .expect("list")
            .stdout;
        let metadata = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(
                build_archive_metadata_command(ArchiveFormat::TarGz, &archive.to_string_lossy())
                    .expect("metadata"),
            )
            .output()
            .expect("metadata")
            .stdout;
        let members =
            validate_archive_members(&names, &metadata, ArchiveFormat::TarGz).expect("members");
        assert_eq!(
            members,
            vec!["logs", "logs/a.txt", "logs/nested", "logs/nested/b.txt"]
        );

        let destination = temp.path().join("restored");
        let extract = ArchiveExtractRequest {
            archive_path: archive.to_string_lossy().into_owned(),
            destination_directory: destination.to_string_lossy().into_owned(),
            format: ArchiveFormat::TarGz,
        };
        let command = build_archive_extract_command(&extract).expect("extract command");
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(&command)
            .output()
            .expect("run extract");
        assert!(
            output.status.success(),
            "extract stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read(destination.join("logs/nested/b.txt")).expect("extracted"),
            b"beta"
        );
    }

    #[cfg(unix)]
    #[test]
    fn generated_batch_rename_command_renames_safely() {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::write(temp.path().join("a one.txt"), b"one").expect("file");
        fs::write(temp.path().join("b two.txt"), b"two").expect("file");
        let root = temp.path().to_string_lossy().into_owned();
        let names = vec!["a one.txt".to_owned(), "b two.txt".to_owned()];
        let rule = BatchRenameRule {
            prefix: "renamed-{n}-".to_owned(),
            ..BatchRenameRule::default()
        };
        let plan = plan_batch_rename(&root, &names, &rule).expect("plan");
        let command = build_batch_rename_command(&plan).expect("command");
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(&command)
            .output()
            .expect("run rename");
        assert!(
            output.status.success(),
            "rename stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(temp.path().join("renamed-1-a one.txt").is_file());
        assert!(temp.path().join("renamed-2-b two.txt").is_file());
    }
}
