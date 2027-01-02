use std::path::Path;

use thiserror::Error;

use crate::error::ComponentError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PathViolation {
    #[error("path is empty")]
    Empty,
    #[error("path is too long")]
    TooLong,
    #[error("path is absolute")]
    Absolute,
    #[error("path contains backslashes")]
    Backslash,
    #[error("path contains a control character")]
    ControlCharacter,
    #[error("path contains a drive or colon")]
    DriveOrColon,
    #[error("path contains an empty segment")]
    EmptySegment,
    #[error("path contains current-directory segment")]
    CurrentDirectory,
    #[error("path contains parent-directory segment")]
    ParentTraversal,
    #[error("path contains a Windows reserved name")]
    WindowsReservedName,
}

pub fn validate_relative_path(path: &str, max_bytes: usize) -> Result<(), PathViolation> {
    if path.is_empty() {
        return Err(PathViolation::Empty);
    }
    if path.len() > max_bytes {
        return Err(PathViolation::TooLong);
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(PathViolation::Absolute);
    }
    if path.contains('\\') {
        return Err(PathViolation::Backslash);
    }
    if path
        .chars()
        .any(|character| character == '\0' || character.is_control())
    {
        return Err(PathViolation::ControlCharacter);
    }
    if path.contains(':') {
        return Err(PathViolation::DriveOrColon);
    }

    for segment in path.split('/') {
        if segment.is_empty() {
            return Err(PathViolation::EmptySegment);
        }
        if segment == "." {
            return Err(PathViolation::CurrentDirectory);
        }
        if segment == ".." {
            return Err(PathViolation::ParentTraversal);
        }
        if segment.ends_with('.') || segment.ends_with(' ') || is_windows_reserved_name(segment) {
            return Err(PathViolation::WindowsReservedName);
        }
    }

    Ok(())
}

pub fn validate_component_id(id: &str, max_bytes: usize) -> Result<(), ComponentError> {
    if !is_safe_identifier(id, max_bytes) {
        return Err(ComponentError::InvalidComponentId);
    }
    if is_windows_reserved_name(id) {
        return Err(ComponentError::InvalidComponentId);
    }
    Ok(())
}

pub fn validate_key_id(key_id: &str, max_bytes: usize) -> Result<(), ComponentError> {
    if is_safe_identifier(key_id, max_bytes) {
        Ok(())
    } else {
        Err(ComponentError::InvalidKeyId)
    }
}

pub(crate) fn validate_generation_id(generation: &str) -> Result<(), ComponentError> {
    let valid = !generation.is_empty()
        && generation.len() <= 64
        && generation
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && generation.as_bytes()[0].is_ascii_alphanumeric();
    if valid {
        Ok(())
    } else {
        Err(ComponentError::InvalidComponentState)
    }
}

fn is_safe_identifier(value: &str, max_bytes: usize) -> bool {
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    value.len() <= max_bytes
        && first.is_ascii_alphanumeric()
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        && !value.ends_with('.')
}

fn is_windows_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|number| number.len() == 1 && matches!(number.as_bytes()[0], b'1'..=b'9'))
}

pub(crate) fn relative_path_components(path: &str) -> impl Iterator<Item = &str> {
    path.split('/')
}

impl From<PathViolation> for ComponentError {
    fn from(value: PathViolation) -> Self {
        Self::UnsafePath(value)
    }
}

pub fn validate_output_path(path: &Path) -> Result<(), PathViolation> {
    let Some(text) = path.to_str() else {
        return Err(PathViolation::ControlCharacter);
    };
    if text.contains('\\') {
        return Err(PathViolation::Backslash);
    }
    if text
        .chars()
        .any(|character| character == '\0' || character.is_control())
    {
        return Err(PathViolation::ControlCharacter);
    }
    Ok(())
}
