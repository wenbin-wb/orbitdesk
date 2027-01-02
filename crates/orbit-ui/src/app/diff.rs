use std::time::{Duration, Instant};

pub(super) const MAX_DIFF_BYTES: usize = 2 * 1024 * 1024;
pub(super) const MAX_DIFF_LINES: usize = 20_000;
pub(super) const EXACT_LCS_LINE_LIMIT: usize = 4_000;
const CHUNK_LINES: usize = 512;
const DEFAULT_TIME_BUDGET: Duration = Duration::from_millis(180);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DiffKind {
    Equal,
    Added,
    Deleted,
    Modified,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DiffLine {
    pub(super) kind: DiffKind,
    pub(super) old_line: Option<usize>,
    pub(super) new_line: Option<usize>,
    pub(super) text: String,
    pub(super) replacement: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DiffLimit {
    TooLargeBytes { bytes: usize, limit: usize },
    TooManyLines { lines: usize, limit: usize },
    Chunked { old_lines: usize, new_lines: usize },
    Timeout,
}

impl DiffLimit {
    pub(super) fn message(&self) -> String {
        match self {
            Self::TooLargeBytes { bytes, limit } => format!(
                "输入大小 {bytes} 字节，超过 {} 的差异分析上限",
                format_bytes(*limit)
            ),
            Self::TooManyLines { lines, limit } => {
                format!("输入共 {lines} 行，超过 {limit} 行的差异分析上限")
            }
            Self::Chunked {
                old_lines,
                new_lines,
            } => format!(
                "输入为 {old_lines}/{new_lines} 行，超过 {EXACT_LCS_LINE_LIMIT} 行精确 LCS 上限，已降级为分块差异"
            ),
            Self::Timeout => "差异计算超过时间预算，已降级为分块差异".to_owned(),
        }
    }

    pub(super) fn is_too_large(&self) -> bool {
        matches!(self, Self::TooLargeBytes { .. } | Self::TooManyLines { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DiffResult {
    pub(super) lines: Vec<DiffLine>,
    pub(super) additions: usize,
    pub(super) deletions: usize,
    pub(super) modifications: usize,
    pub(super) approximate: bool,
    pub(super) limited: Option<DiffLimit>,
}

impl DiffResult {
    pub(super) fn has_changes(&self) -> bool {
        self.additions > 0 || self.deletions > 0 || self.modifications > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MergeResult {
    pub(super) content: String,
    pub(super) conflicts: usize,
    pub(super) approximate: bool,
    pub(super) limited: Option<DiffLimit>,
}

impl MergeResult {
    pub(super) fn has_usable_result(&self) -> bool {
        !self.limited.as_ref().is_some_and(DiffLimit::is_too_large)
    }
}

#[derive(Clone, Debug)]
struct Document {
    lines: Vec<String>,
    trailing_newline: bool,
}

impl Document {
    fn parse(text: &str) -> Self {
        let trailing_newline = text.ends_with('\n');
        let mut lines = text.split('\n').map(str::to_owned).collect::<Vec<_>>();
        if trailing_newline {
            lines.pop();
        }
        if text.is_empty() {
            lines.clear();
        }
        Self {
            lines,
            trailing_newline,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawOp {
    Equal { old: usize, new: usize },
    Delete { old: usize },
    Insert { new: usize },
}

#[derive(Debug)]
struct EngineOutcome {
    raw: Vec<RawOp>,
    limited: Option<DiffLimit>,
}

#[derive(Clone, Debug)]
struct Change {
    start: usize,
    end: usize,
    lines: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Local,
    Remote,
}

#[derive(Debug)]
struct SidedChange {
    side: Side,
    change: Change,
}

pub(super) fn line_count(text: &str) -> usize {
    text.split('\n').count()
}

pub(super) fn diff_lines(old: &str, new: &str) -> DiffResult {
    diff_lines_with_budget(old, new, DEFAULT_TIME_BUDGET)
}

pub(super) fn diff_lines_with_budget(old: &str, new: &str, budget: Duration) -> DiffResult {
    if let Some(limited) = pair_limit(old, new) {
        return DiffResult {
            lines: Vec::new(),
            additions: 0,
            deletions: 0,
            modifications: 0,
            approximate: false,
            limited: Some(limited),
        };
    }
    let old_doc = Document::parse(old);
    let new_doc = Document::parse(new);
    let outcome = compute_raw(&old_doc.lines, &new_doc.lines, budget);
    build_diff_result(&old_doc, &new_doc, outcome)
}

pub(super) fn merge_lines(base: &str, local: &str, remote: &str) -> MergeResult {
    merge_lines_with_budget(base, local, remote, DEFAULT_TIME_BUDGET)
}

pub(super) fn merge_lines_with_budget(
    base: &str,
    local: &str,
    remote: &str,
    budget: Duration,
) -> MergeResult {
    if let Some(limited) = triple_limit(base, local, remote) {
        return MergeResult {
            content: String::new(),
            conflicts: 0,
            approximate: false,
            limited: Some(limited),
        };
    }
    if local == base && remote == base {
        return clean_merge(base.to_owned(), 0, None);
    }
    if local == base {
        return clean_merge(remote.to_owned(), 0, None);
    }
    if remote == base || local == remote {
        return clean_merge(local.to_owned(), 0, None);
    }

    let base_doc = Document::parse(base);
    let local_doc = Document::parse(local);
    let remote_doc = Document::parse(remote);

    let merge_started = Instant::now();
    let local_outcome = compute_raw(&base_doc.lines, &local_doc.lines, budget);
    let remaining_budget = budget.saturating_sub(merge_started.elapsed());
    let remote_outcome = compute_raw(&base_doc.lines, &remote_doc.lines, remaining_budget);
    let limits = [local_outcome.limited, remote_outcome.limited]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let limited = limits
        .iter()
        .find(|limit| limit.is_too_large())
        .cloned()
        .or_else(|| limits.into_iter().next());
    let approximate = matches!(
        limited,
        Some(DiffLimit::Chunked { .. } | DiffLimit::Timeout)
    );

    let local_changes = changes_from_raw(&local_outcome.raw, &local_doc.lines);
    let remote_changes = changes_from_raw(&remote_outcome.raw, &remote_doc.lines);
    let mut sided = Vec::with_capacity(local_changes.len() + remote_changes.len());
    sided.extend(local_changes.into_iter().map(|change| SidedChange {
        side: Side::Local,
        change,
    }));
    sided.extend(remote_changes.into_iter().map(|change| SidedChange {
        side: Side::Remote,
        change,
    }));
    sided.sort_by_key(|item| {
        (
            item.change.start,
            item.change.end,
            usize::from(item.side == Side::Remote),
        )
    });

    let mut merged = Vec::with_capacity(base_doc.lines.len());
    let mut conflicts = 0;
    let mut base_cursor = 0;
    let mut index = 0;
    while index < sided.len() {
        let cluster_start = sided[index].change.start;
        let mut cluster_end = sided[index].change.end;
        let mut cluster_end_index = index + 1;
        while cluster_end_index < sided.len() {
            let next = &sided[cluster_end_index].change;
            if changes_touch(cluster_start, cluster_end, next.start, next.end) {
                cluster_end = cluster_end.max(next.end);
                cluster_end_index += 1;
            } else {
                break;
            }
        }
        merged.extend(base_doc.lines[base_cursor..cluster_start].iter().cloned());
        let cluster = &sided[index..cluster_end_index];
        let local_changes = cluster
            .iter()
            .filter(|item| item.side == Side::Local)
            .map(|item| &item.change)
            .collect::<Vec<_>>();
        let remote_changes = cluster
            .iter()
            .filter(|item| item.side == Side::Remote)
            .map(|item| &item.change)
            .collect::<Vec<_>>();
        let local_version =
            apply_changes(&base_doc.lines, cluster_start, cluster_end, &local_changes);
        let remote_version =
            apply_changes(&base_doc.lines, cluster_start, cluster_end, &remote_changes);
        match (local_changes.is_empty(), remote_changes.is_empty()) {
            (false, true) => merged.extend(local_version),
            (true, false) => merged.extend(remote_version),
            (false, false) if local_version == remote_version => merged.extend(local_version),
            (false, false) => {
                conflicts += 1;
                append_conflict(&mut merged, local_version, remote_version);
            }
            (true, true) => {}
        }
        base_cursor = cluster_end.max(base_cursor);
        index = cluster_end_index;
    }
    merged.extend(base_doc.lines[base_cursor..].iter().cloned());

    let trailing_newline = if local_doc.trailing_newline == remote_doc.trailing_newline
        || local_doc.trailing_newline != base_doc.trailing_newline
    {
        local_doc.trailing_newline && !merged.is_empty()
    } else {
        remote_doc.trailing_newline && !merged.is_empty()
    };
    MergeResult {
        content: render_lines(merged, trailing_newline),
        conflicts,
        approximate,
        limited,
    }
}

fn clean_merge(content: String, conflicts: usize, limited: Option<DiffLimit>) -> MergeResult {
    MergeResult {
        content,
        conflicts,
        approximate: matches!(
            limited,
            Some(DiffLimit::Chunked { .. } | DiffLimit::Timeout)
        ),
        limited,
    }
}

fn pair_limit(old: &str, new: &str) -> Option<DiffLimit> {
    [old, new].into_iter().find_map(limit_for_text)
}

fn triple_limit(base: &str, local: &str, remote: &str) -> Option<DiffLimit> {
    [base, local, remote].into_iter().find_map(limit_for_text)
}

fn limit_for_text(text: &str) -> Option<DiffLimit> {
    let bytes = text.len();
    if bytes > MAX_DIFF_BYTES {
        return Some(DiffLimit::TooLargeBytes {
            bytes,
            limit: MAX_DIFF_BYTES,
        });
    }
    let lines = line_count(text);
    if lines > MAX_DIFF_LINES {
        return Some(DiffLimit::TooManyLines {
            lines,
            limit: MAX_DIFF_LINES,
        });
    }
    None
}

fn compute_raw(old: &[String], new: &[String], budget: Duration) -> EngineOutcome {
    let start = Instant::now();
    let deadline = start.checked_add(budget);
    let mut prefix = 0;
    let max_prefix = old.len().min(new.len());
    while prefix < max_prefix && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut old_end = old.len();
    let mut new_end = new.len();
    while old_end > prefix && new_end > prefix && old[old_end - 1] == new[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }

    let mut raw = Vec::with_capacity(old.len() + new.len());
    raw.extend((0..prefix).map(|index| RawOp::Equal {
        old: index,
        new: index,
    }));

    let old_middle = &old[prefix..old_end];
    let new_middle = &new[prefix..new_end];
    let mut limited = None;
    if !old_middle.is_empty() || !new_middle.is_empty() {
        let use_exact = old_middle.len() <= EXACT_LCS_LINE_LIMIT
            && new_middle.len() <= EXACT_LCS_LINE_LIMIT
            && !budget.is_zero();
        let exact = if use_exact {
            exact_lcs_region(old_middle, new_middle, prefix, prefix, deadline)
        } else {
            None
        };
        if let Some(exact) = exact {
            raw.extend(exact);
        } else {
            limited = Some(
                if budget.is_zero() || deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    DiffLimit::Timeout
                } else {
                    DiffLimit::Chunked {
                        old_lines: old.len(),
                        new_lines: new.len(),
                    }
                },
            );
            raw.extend(chunked_diff_region(old_middle, new_middle, prefix, prefix));
        }
    }

    raw.extend((0..old.len() - old_end).map(|offset| RawOp::Equal {
        old: old_end + offset,
        new: new_end + offset,
    }));
    EngineOutcome { raw, limited }
}

fn exact_lcs_region(
    old: &[String],
    new: &[String],
    old_offset: usize,
    new_offset: usize,
    deadline: Option<Instant>,
) -> Option<Vec<RawOp>> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return None;
    }
    let mut prefix = 0;
    let max_prefix = old.len().min(new.len());
    while prefix < max_prefix && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut old_end = old.len();
    let mut new_end = new.len();
    while old_end > prefix && new_end > prefix && old[old_end - 1] == new[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }

    let old_middle = &old[prefix..old_end];
    let new_middle = &new[prefix..new_end];
    let mut raw = Vec::with_capacity(old.len() + new.len());
    raw.extend((0..prefix).map(|index| RawOp::Equal {
        old: old_offset + index,
        new: new_offset + index,
    }));

    if !old_middle.is_empty() && !new_middle.is_empty() {
        let rows = old_middle.len();
        let columns = new_middle.len();
        if rows > u16::MAX as usize || columns > u16::MAX as usize {
            return None;
        }
        let stride = columns + 1;
        let mut table = vec![0_u16; (rows + 1) * stride];
        for row in (0..rows).rev() {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return None;
            }
            let next_row = (row + 1) * stride;
            let current_row = row * stride;
            for column in (0..columns).rev() {
                table[current_row + column] = if old_middle[row] == new_middle[column] {
                    table[next_row + column + 1] + 1
                } else {
                    table[next_row + column].max(table[current_row + column + 1])
                };
            }
        }
        let mut row = 0;
        let mut column = 0;
        while row < rows && column < columns {
            if old_middle[row] == new_middle[column] {
                raw.push(RawOp::Equal {
                    old: old_offset + prefix + row,
                    new: new_offset + prefix + column,
                });
                row += 1;
                column += 1;
            } else if table[(row + 1) * stride + column] >= table[row * stride + column + 1] {
                raw.push(RawOp::Delete {
                    old: old_offset + prefix + row,
                });
                row += 1;
            } else {
                raw.push(RawOp::Insert {
                    new: new_offset + prefix + column,
                });
                column += 1;
            }
        }
        raw.extend((row..rows).map(|index| RawOp::Delete {
            old: old_offset + prefix + index,
        }));
        raw.extend((column..columns).map(|index| RawOp::Insert {
            new: new_offset + prefix + index,
        }));
    } else {
        raw.extend((0..old_middle.len()).map(|index| RawOp::Delete {
            old: old_offset + prefix + index,
        }));
        raw.extend((0..new_middle.len()).map(|index| RawOp::Insert {
            new: new_offset + prefix + index,
        }));
    }

    raw.extend((0..old.len() - old_end).map(|index| RawOp::Equal {
        old: old_offset + old_end + index,
        new: new_offset + new_end + index,
    }));
    Some(raw)
}

fn chunked_diff_region(
    old: &[String],
    new: &[String],
    old_offset: usize,
    new_offset: usize,
) -> Vec<RawOp> {
    let mut raw = Vec::with_capacity(old.len() + new.len());
    let mut old_cursor = 0;
    let mut new_cursor = 0;
    while old_cursor < old.len() || new_cursor < new.len() {
        let old_end = (old_cursor + CHUNK_LINES).min(old.len());
        let new_end = (new_cursor + CHUNK_LINES).min(new.len());
        let old_chunk = &old[old_cursor..old_end];
        let new_chunk = &new[new_cursor..new_end];
        if !old_chunk.is_empty() && !new_chunk.is_empty() {
            if let Some(chunk) = exact_lcs_region(
                old_chunk,
                new_chunk,
                old_offset + old_cursor,
                new_offset + new_cursor,
                None,
            ) {
                raw.extend(chunk);
            } else {
                raw.extend((old_cursor..old_end).map(|index| RawOp::Delete {
                    old: old_offset + index,
                }));
                raw.extend((new_cursor..new_end).map(|index| RawOp::Insert {
                    new: new_offset + index,
                }));
            }
        } else {
            raw.extend((old_cursor..old_end).map(|index| RawOp::Delete {
                old: old_offset + index,
            }));
            raw.extend((new_cursor..new_end).map(|index| RawOp::Insert {
                new: new_offset + index,
            }));
        }
        old_cursor = old_end;
        new_cursor = new_end;
    }
    raw
}

fn build_diff_result(old_doc: &Document, new_doc: &Document, outcome: EngineOutcome) -> DiffResult {
    let mut lines = Vec::with_capacity(outcome.raw.len());
    let mut additions = 0;
    let mut deletions = 0;
    let mut modifications = 0;
    let mut index = 0;
    while index < outcome.raw.len() {
        match outcome.raw[index] {
            RawOp::Equal { old, new } => {
                lines.push(DiffLine {
                    kind: DiffKind::Equal,
                    old_line: Some(old + 1),
                    new_line: Some(new + 1),
                    text: old_doc.lines[old].clone(),
                    replacement: None,
                });
                index += 1;
            }
            _ => {
                let mut deleted = Vec::new();
                let mut inserted = Vec::new();
                while index < outcome.raw.len() {
                    match outcome.raw[index] {
                        RawOp::Equal { .. } => break,
                        RawOp::Delete { old } => deleted.push(old),
                        RawOp::Insert { new } => inserted.push(new),
                    }
                    index += 1;
                }
                let paired = deleted.len().min(inserted.len());
                for pair in 0..paired {
                    lines.push(DiffLine {
                        kind: DiffKind::Modified,
                        old_line: Some(deleted[pair] + 1),
                        new_line: Some(inserted[pair] + 1),
                        text: old_doc.lines[deleted[pair]].clone(),
                        replacement: Some(new_doc.lines[inserted[pair]].clone()),
                    });
                    additions += 1;
                    deletions += 1;
                    modifications += 1;
                }
                for old in &deleted[paired..] {
                    lines.push(DiffLine {
                        kind: DiffKind::Deleted,
                        old_line: Some(old + 1),
                        new_line: None,
                        text: old_doc.lines[*old].clone(),
                        replacement: None,
                    });
                    deletions += 1;
                }
                for new in &inserted[paired..] {
                    lines.push(DiffLine {
                        kind: DiffKind::Added,
                        old_line: None,
                        new_line: Some(new + 1),
                        text: new_doc.lines[*new].clone(),
                        replacement: None,
                    });
                    additions += 1;
                }
            }
        }
    }
    DiffResult {
        lines,
        additions,
        deletions,
        modifications,
        approximate: matches!(
            outcome.limited,
            Some(DiffLimit::Chunked { .. } | DiffLimit::Timeout)
        ),
        limited: outcome.limited,
    }
}

fn changes_from_raw(raw: &[RawOp], new_lines: &[String]) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut current: Option<Change> = None;
    let mut base_cursor = 0;
    for operation in raw {
        match *operation {
            RawOp::Equal { old, .. } => {
                if let Some(change) = current.take() {
                    changes.push(change);
                }
                base_cursor = old + 1;
            }
            RawOp::Delete { old } => {
                let change = current.get_or_insert_with(|| Change {
                    start: base_cursor.min(old),
                    end: old,
                    lines: Vec::new(),
                });
                change.start = change.start.min(old);
                change.end = change.end.max(old + 1);
                base_cursor = old + 1;
            }
            RawOp::Insert { new } => {
                let change = current.get_or_insert_with(|| Change {
                    start: base_cursor,
                    end: base_cursor,
                    lines: Vec::new(),
                });
                change.lines.push(new_lines[new].clone());
            }
        }
    }
    if let Some(change) = current {
        changes.push(change);
    }
    changes
}

fn changes_touch(a_start: usize, a_end: usize, b_start: usize, b_end: usize) -> bool {
    match (a_start == a_end, b_start == b_end) {
        (true, true) => a_start == b_start,
        (true, false) => b_start <= a_start && a_start <= b_end,
        (false, true) => a_start <= b_start && b_start <= a_end,
        (false, false) => a_start < b_end && b_start < a_end,
    }
}

fn apply_changes(base: &[String], start: usize, end: usize, changes: &[&Change]) -> Vec<String> {
    let mut output = Vec::new();
    let mut cursor = start;
    for change in changes {
        if change.start > cursor {
            output.extend(base[cursor..change.start].iter().cloned());
        }
        output.extend(change.lines.iter().cloned());
        cursor = cursor.max(change.end);
    }
    if cursor < end {
        output.extend(base[cursor..end].iter().cloned());
    }
    output
}

fn append_conflict(output: &mut Vec<String>, local: Vec<String>, remote: Vec<String>) {
    output.push("<<<<<<< 本地".to_owned());
    output.extend(local);
    output.push("=======".to_owned());
    output.extend(remote);
    output.push(">>>>>>> 远端".to_owned());
}

fn render_lines(lines: Vec<String>, trailing_newline: bool) -> String {
    let mut output = lines.join("\n");
    if trailing_newline && !output.is_empty() {
        output.push('\n');
    }
    output
}

fn format_bytes(bytes: usize) -> String {
    if bytes >= 1024 * 1024 && bytes.is_multiple_of(1024 * 1024) {
        format!("{} MiB", bytes / (1024 * 1024))
    } else if bytes >= 1024 && bytes.is_multiple_of(1024) {
        format!("{} KiB", bytes / 1024)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        DiffKind, DiffLimit, MAX_DIFF_BYTES, MAX_DIFF_LINES, diff_lines, diff_lines_with_budget,
        line_count, merge_lines,
    };

    #[test]
    fn identical_and_empty_documents_have_no_changes() {
        let empty = diff_lines("", "");
        assert!(empty.lines.is_empty());
        assert!(!empty.has_changes());
        assert!(empty.limited.is_none());

        let identical = diff_lines("alpha\nbeta\n", "alpha\nbeta\n");
        assert!(!identical.has_changes());
        assert_eq!(identical.lines.len(), 2);
        assert!(
            identical
                .lines
                .iter()
                .all(|line| line.kind == DiffKind::Equal)
        );
    }

    #[test]
    fn pure_additions_and_deletions_report_line_numbers_and_stats() {
        let added = diff_lines("a\nc\n", "a\nb\nc\n");
        assert_eq!(added.additions, 1);
        assert_eq!(added.deletions, 0);
        let insertion = added
            .lines
            .iter()
            .find(|line| line.kind == DiffKind::Added)
            .expect("added line");
        assert_eq!(insertion.old_line, None);
        assert_eq!(insertion.new_line, Some(2));
        assert_eq!(insertion.text, "b");

        let deleted = diff_lines("a\nb\nc\n", "a\nc\n");
        assert_eq!(deleted.additions, 0);
        assert_eq!(deleted.deletions, 1);
        let removal = deleted
            .lines
            .iter()
            .find(|line| line.kind == DiffKind::Deleted)
            .expect("deleted line");
        assert_eq!(removal.old_line, Some(2));
        assert_eq!(removal.new_line, None);
        assert_eq!(removal.text, "b");
    }

    #[test]
    fn modified_lines_are_paired_with_both_versions() {
        let result = diff_lines("alpha\nvalue = 1\nomega\n", "alpha\nvalue = 2\nomega\n");
        assert_eq!(result.modifications, 1);
        assert_eq!(result.additions, 1);
        assert_eq!(result.deletions, 1);
        let modified = result
            .lines
            .iter()
            .find(|line| line.kind == DiffKind::Modified)
            .expect("modified line");
        assert_eq!(modified.old_line, Some(2));
        assert_eq!(modified.new_line, Some(2));
        assert_eq!(modified.text, "value = 1");
        assert_eq!(modified.replacement.as_deref(), Some("value = 2"));
    }

    #[test]
    fn unicode_lines_diff_without_byte_boundary_errors() {
        let result = diff_lines("你好 🌍\n旧内容\n尾行 🚀\n", "你好 🌍\n新内容\n尾行 🚀\n");
        assert_eq!(result.modifications, 1);
        let modified = result
            .lines
            .iter()
            .find(|line| line.kind == DiffKind::Modified)
            .expect("modified unicode line");
        assert_eq!(modified.text, "旧内容");
        assert_eq!(modified.replacement.as_deref(), Some("新内容"));
    }

    #[test]
    fn documents_over_exact_lcs_limit_fall_back_safely() {
        let old = (0..(super::EXACT_LCS_LINE_LIMIT + 100))
            .map(|index| format!("old line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let new = (0..(super::EXACT_LCS_LINE_LIMIT + 100))
            .map(|index| format!("new line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let result = diff_lines(&old, &new);
        assert!(result.approximate);
        assert!(matches!(result.limited, Some(DiffLimit::Chunked { .. })));
        assert!(result.has_changes());
    }

    #[test]
    fn exhausted_budget_falls_back_to_chunked_diff() {
        let result = diff_lines_with_budget("a\nb\nc\n", "a\nx\nc\n", Duration::ZERO);
        assert!(result.approximate);
        assert_eq!(result.limited, Some(DiffLimit::Timeout));
        assert_eq!(result.modifications, 1);
        assert_eq!(result.additions, 1);
        assert_eq!(result.deletions, 1);
    }

    #[test]
    fn oversized_inputs_are_rejected_without_diffing() {
        let old = "x".repeat(MAX_DIFF_BYTES + 1);
        let result = diff_lines(&old, "");
        assert!(result.lines.is_empty());
        assert!(matches!(
            result.limited,
            Some(DiffLimit::TooLargeBytes { .. })
        ));

        let too_many_lines = vec!["line"; MAX_DIFF_LINES + 1].join("\n");
        let result = diff_lines(&too_many_lines, "");
        assert!(result.lines.is_empty());
        assert!(matches!(
            result.limited,
            Some(DiffLimit::TooManyLines { .. })
        ));
    }

    #[test]
    fn non_overlapping_three_way_changes_merge_cleanly() {
        let base = "one\ntwo\nthree\nfour\n";
        let local = "ONE\ntwo\nthree\nfour\n";
        let remote = "one\ntwo\nthree\nFOUR\n";
        let result = merge_lines(base, local, remote);
        assert_eq!(result.conflicts, 0);
        assert_eq!(result.content, "ONE\ntwo\nthree\nFOUR\n");
        assert!(!result.approximate);
    }

    #[test]
    fn overlapping_three_way_changes_keep_both_sides_as_conflict() {
        let base = "header\nvalue = 0\nfooter\n";
        let local = "header\nvalue = 1\nfooter\n";
        let remote = "header\nvalue = 2\nfooter\n";
        let result = merge_lines(base, local, remote);
        assert_eq!(result.conflicts, 1);
        assert!(result.content.contains("<<<<<<< 本地"));
        assert!(result.content.contains("value = 1"));
        assert!(result.content.contains("======="));
        assert!(result.content.contains("value = 2"));
        assert!(result.content.contains(">>>>>>> 远端"));
    }

    #[test]
    fn identical_changes_are_deduplicated_and_trailing_newline_is_preserved() {
        let base = "alpha\nbeta\n";
        let changed = "alpha\nBETA\n";
        let result = merge_lines(base, changed, changed);
        assert_eq!(result.conflicts, 0);
        assert_eq!(result.content, "alpha\nBETA\n");
        assert!(result.content.ends_with('\n'));
    }

    #[test]
    fn merge_rejects_oversized_inputs_with_a_notice() {
        let huge = "z".repeat(MAX_DIFF_BYTES + 1);
        let result = merge_lines("base", &huge, "remote");
        assert!(!result.has_usable_result());
        assert!(matches!(
            result.limited,
            Some(DiffLimit::TooLargeBytes { .. })
        ));
    }

    #[test]
    fn editor_line_count_includes_the_trailing_empty_line() {
        assert_eq!(line_count(""), 1);
        assert_eq!(line_count("one"), 1);
        assert_eq!(line_count("one\n"), 2);
        assert_eq!(line_count("one\ntwo"), 2);
    }
}
