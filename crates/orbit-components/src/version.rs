use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

pub const DEFAULT_MAX_VERSION_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum VersionError {
    #[error("semantic version is too long")]
    TooLong,
    #[error("semantic version does not follow SemVer 2.0.0")]
    InvalidFormat,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PrereleaseIdentifier {
    Numeric(u64),
    AlphaNumeric(String),
}

impl Ord for PrereleaseIdentifier {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(left), Self::Numeric(right)) => left.cmp(right),
            (Self::Numeric(_), Self::AlphaNumeric(_)) => Ordering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNumeric(left), Self::AlphaNumeric(right)) => left.cmp(right),
        }
    }
}

impl PartialOrd for PrereleaseIdentifier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A strict SemVer 2.0.0 version.
///
/// Build metadata is preserved for serialization, but equality, ordering, and
/// hashing follow SemVer precedence and therefore ignore build metadata.
#[derive(Clone, Debug)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<PrereleaseIdentifier>,
    build: Vec<String>,
}

impl Version {
    pub fn parse(input: &str) -> Result<Self, VersionError> {
        Self::parse_with_limit(input, DEFAULT_MAX_VERSION_BYTES)
    }

    pub fn parse_with_limit(input: &str, max_bytes: usize) -> Result<Self, VersionError> {
        if input.len() > max_bytes {
            return Err(VersionError::TooLong);
        }
        if input.is_empty() || !input.is_ascii() {
            return Err(VersionError::InvalidFormat);
        }
        if input.bytes().any(|byte| byte.is_ascii_whitespace()) {
            return Err(VersionError::InvalidFormat);
        }

        let (without_build, build) = match input.split_once('+') {
            Some((version, build)) => {
                if build.contains('+') {
                    return Err(VersionError::InvalidFormat);
                }
                (version, Some(build))
            }
            None => (input, None),
        };
        let (core, prerelease) = match without_build.split_once('-') {
            Some((core, prerelease)) => (core, Some(prerelease)),
            None => (without_build, None),
        };

        let mut core_parts = core.split('.');
        let major = parse_core_number(core_parts.next())?;
        let minor = parse_core_number(core_parts.next())?;
        let patch = parse_core_number(core_parts.next())?;
        if core_parts.next().is_some() {
            return Err(VersionError::InvalidFormat);
        }

        let prerelease = match prerelease {
            Some(prerelease) => parse_prerelease(prerelease)?,
            None => Vec::new(),
        };
        let build = match build {
            Some(build) => parse_build(build)?,
            None => Vec::new(),
        };

        Ok(Self {
            major,
            minor,
            patch,
            prerelease,
            build,
        })
    }

    pub const fn major(&self) -> u64 {
        self.major
    }

    pub const fn minor(&self) -> u64 {
        self.minor
    }

    pub const fn patch(&self) -> u64 {
        self.patch
    }

    pub fn has_prerelease(&self) -> bool {
        !self.prerelease.is_empty()
    }

    pub fn has_build_metadata(&self) -> bool {
        !self.build.is_empty()
    }

    pub fn encoded_len(&self) -> usize {
        decimal_len(self.major)
            + decimal_len(self.minor)
            + decimal_len(self.patch)
            + 2
            + self
                .prerelease
                .iter()
                .map(|identifier| match identifier {
                    PrereleaseIdentifier::Numeric(number) => decimal_len(*number),
                    PrereleaseIdentifier::AlphaNumeric(text) => text.len(),
                })
                .sum::<usize>()
            + self.prerelease.len().saturating_sub(1)
            + usize::from(!self.build.is_empty())
            + self.build.iter().map(String::len).sum::<usize>()
            + self.build.len().saturating_sub(1)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(
                || match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => self.prerelease.cmp(&other.prerelease),
                },
            )
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl Hash for Version {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.major.hash(state);
        self.minor.hash(state);
        self.patch.hash(state);
        self.prerelease.hash(state);
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.prerelease.is_empty() {
            formatter.write_str("-")?;
            for (index, identifier) in self.prerelease.iter().enumerate() {
                if index > 0 {
                    formatter.write_str(".")?;
                }
                match identifier {
                    PrereleaseIdentifier::Numeric(number) => write!(formatter, "{number}")?,
                    PrereleaseIdentifier::AlphaNumeric(text) => formatter.write_str(text)?,
                }
            }
        }
        if !self.build.is_empty() {
            formatter.write_str("+")?;
            formatter.write_str(&self.build.join("."))?;
        }
        Ok(())
    }
}

impl FromStr for Version {
    type Err = VersionError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::parse(input)
    }
}

impl Serialize for Version {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct VersionVisitor;

        impl Visitor<'_> for VersionVisitor {
            type Value = Version;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a SemVer 2.0.0 version string")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Version::parse(value).map_err(|_| E::custom("semantic version is invalid"))
            }
        }

        deserializer.deserialize_str(VersionVisitor)
    }
}

fn parse_core_number(part: Option<&str>) -> Result<u64, VersionError> {
    let part = part.ok_or(VersionError::InvalidFormat)?;
    if !is_numeric_identifier(part) || (part.len() > 1 && part.starts_with('0')) {
        return Err(VersionError::InvalidFormat);
    }
    part.parse().map_err(|_| VersionError::InvalidFormat)
}

fn parse_prerelease(input: &str) -> Result<Vec<PrereleaseIdentifier>, VersionError> {
    if input.is_empty() {
        return Err(VersionError::InvalidFormat);
    }
    input
        .split('.')
        .map(|part| {
            if part.is_empty() || !is_identifier(part) {
                return Err(VersionError::InvalidFormat);
            }
            if part.bytes().all(|byte| byte.is_ascii_digit()) {
                if part.len() > 1 && part.starts_with('0') {
                    return Err(VersionError::InvalidFormat);
                }
                part.parse()
                    .map(PrereleaseIdentifier::Numeric)
                    .map_err(|_| VersionError::InvalidFormat)
            } else {
                Ok(PrereleaseIdentifier::AlphaNumeric(part.to_owned()))
            }
        })
        .collect()
}

fn parse_build(input: &str) -> Result<Vec<String>, VersionError> {
    if input.is_empty() {
        return Err(VersionError::InvalidFormat);
    }
    input
        .split('.')
        .map(|part| {
            if part.is_empty() || !is_identifier(part) {
                Err(VersionError::InvalidFormat)
            } else {
                Ok(part.to_owned())
            }
        })
        .collect()
}

fn is_numeric_identifier(input: &str) -> bool {
    !input.is_empty() && input.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_identifier(input: &str) -> bool {
    input
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

const fn decimal_len(mut value: u64) -> usize {
    let mut digits = 1;
    while value >= 10 {
        value /= 10;
        digits += 1;
    }
    digits
}
