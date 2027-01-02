use std::collections::{HashMap, HashSet};
use std::convert::TryFrom;

use crc32fast::Hasher;
use flate2::{Decompress, FlushDecompress, Status};

use crate::error::ComponentError;
use crate::limits::ComponentLimits;
use crate::path::validate_relative_path;

const EOCD_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const CENTRAL_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const LOCAL_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];
const DESCRIPTOR_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x07, 0x08];

const FLAG_ENCRYPTED: u16 = 0x0001;
const FLAG_STRONG_ENCRYPTION: u16 = 0x0040;
const FLAG_DATA_DESCRIPTOR: u16 = 0x0008;
const FLAG_UTF8: u16 = 0x0800;
const ALLOWED_FLAGS: u16 = 0x080e;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompressionMethod {
    Stored,
    Deflated,
}

#[derive(Debug, Clone)]
pub(crate) struct ZipEntry {
    pub(crate) name: String,
    pub(crate) method: CompressionMethod,
    pub(crate) crc32: u32,
    pub(crate) compressed_size: u64,
    pub(crate) uncompressed_size: u64,
    pub(crate) data_start: usize,
    pub(crate) data_end: usize,
}

#[derive(Debug)]
struct CentralEntry {
    name: String,
    name_bytes: Vec<u8>,
    flags: u16,
    method: CompressionMethod,
    crc32: u32,
    compressed_size: u32,
    uncompressed_size: u32,
    local_offset: usize,
    data_descriptor: bool,
}

#[derive(Debug)]
pub(crate) struct ZipArchive<'a> {
    data: &'a [u8],
    entries: Vec<ZipEntry>,
    by_name: HashMap<String, usize>,
}

impl<'a> ZipArchive<'a> {
    pub(crate) fn parse(data: &'a [u8], limits: &ComponentLimits) -> Result<Self, ComponentError> {
        if data.len() > limits.max_package_bytes {
            return Err(ComponentError::PackageTooLarge);
        }
        let eocd_offset = find_eocd(data)?;
        let eocd = slice(data, eocd_offset, 22)?;
        let disk_number = u16_at(eocd, 4)?;
        let central_disk = u16_at(eocd, 6)?;
        let entries_on_disk = u16_at(eocd, 8)?;
        let entries_total = u16_at(eocd, 10)?;
        let central_size = u32_at(eocd, 12)?;
        let central_offset = u32_at(eocd, 16)?;

        if disk_number == u16::MAX
            || central_disk == u16::MAX
            || entries_on_disk == u16::MAX
            || entries_total == u16::MAX
            || central_size == u32::MAX
            || central_offset == u32::MAX
        {
            return Err(ComponentError::Zip64Unsupported);
        }
        if disk_number != 0 || central_disk != 0 || entries_on_disk != entries_total {
            return Err(ComponentError::MultiDiskUnsupported);
        }
        if usize::from(entries_total) > limits.max_entries {
            return Err(ComponentError::TooManyEntries);
        }
        if usize::try_from(central_size).map_err(|_| ComponentError::CentralDirectoryTooLarge)?
            > limits.max_central_directory_bytes
        {
            return Err(ComponentError::CentralDirectoryTooLarge);
        }

        let central_offset = usize::try_from(central_offset)
            .map_err(|_| ComponentError::CentralDirectoryMismatch)?;
        let central_size =
            usize::try_from(central_size).map_err(|_| ComponentError::CentralDirectoryMismatch)?;
        let central_end = central_offset
            .checked_add(central_size)
            .ok_or(ComponentError::CentralDirectoryMismatch)?;
        if central_end != eocd_offset {
            return Err(ComponentError::CentralDirectoryMismatch);
        }
        if central_size < usize::from(entries_total) * 46 {
            return Err(ComponentError::CentralDirectoryMismatch);
        }

        let central_entries = parse_central_directory(
            data,
            central_offset,
            central_end,
            usize::from(entries_total),
            limits,
        )?;
        let entries = parse_local_entries(data, central_offset, central_entries)?;

        let mut by_name = HashMap::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            by_name.insert(entry.name.clone(), index);
        }
        Ok(Self {
            data,
            entries,
            by_name,
        })
    }

    pub(crate) fn entry_index(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    pub(crate) fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    pub(crate) fn read_entry_vec(
        &self,
        index: usize,
        limits: &ComponentLimits,
        max_output: u64,
    ) -> Result<Vec<u8>, ComponentError> {
        let entry = self.entries.get(index).ok_or(ComponentError::InvalidZip)?;
        let initial_capacity = usize::try_from(entry.uncompressed_size.min(max_output))
            .map_err(|_| ComponentError::DecompressionLimitExceeded)?;
        let mut output = Vec::with_capacity(initial_capacity);
        self.decode_entry(index, limits, max_output, |chunk| {
            output.extend_from_slice(chunk);
            Ok(())
        })?;
        Ok(output)
    }

    pub(crate) fn decode_entry<F>(
        &self,
        index: usize,
        limits: &ComponentLimits,
        max_output: u64,
        mut consumer: F,
    ) -> Result<(), ComponentError>
    where
        F: FnMut(&[u8]) -> Result<(), ComponentError>,
    {
        let entry = self.entries.get(index).ok_or(ComponentError::InvalidZip)?;
        if entry.uncompressed_size > max_output {
            return Err(ComponentError::DecompressionLimitExceeded);
        }
        if entry.method == CompressionMethod::Stored
            && entry.compressed_size != entry.uncompressed_size
        {
            return Err(ComponentError::SizeMismatch);
        }
        validate_compression_ratio(
            entry.compressed_size,
            entry.uncompressed_size,
            limits.max_compression_ratio,
        )?;

        let compressed = self
            .data
            .get(entry.data_start..entry.data_end)
            .ok_or(ComponentError::MissingPayloadData)?;
        let mut crc = Hasher::new();
        let mut produced = 0_u64;
        let mut consume = |chunk: &[u8]| -> Result<(), ComponentError> {
            let chunk_len = u64::try_from(chunk.len()).map_err(|_| ComponentError::SizeMismatch)?;
            produced = produced
                .checked_add(chunk_len)
                .ok_or(ComponentError::SizeMismatch)?;
            if produced > entry.uncompressed_size {
                return Err(ComponentError::SizeMismatch);
            }
            if produced > max_output {
                return Err(ComponentError::DecompressionLimitExceeded);
            }
            crc.update(chunk);
            consumer(chunk)
        };

        match entry.method {
            CompressionMethod::Stored => {
                for chunk in compressed.chunks(32 * 1024) {
                    consume(chunk)?;
                }
            }
            CompressionMethod::Deflated => {
                decompress_deflate(
                    compressed,
                    entry.uncompressed_size,
                    max_output,
                    &mut consume,
                )?;
            }
        }

        if produced != entry.uncompressed_size {
            return Err(ComponentError::SizeMismatch);
        }
        if crc.finalize() != entry.crc32 {
            return Err(ComponentError::CrcMismatch);
        }
        Ok(())
    }
}

fn parse_central_directory(
    data: &[u8],
    central_offset: usize,
    central_end: usize,
    entry_count: usize,
    limits: &ComponentLimits,
) -> Result<Vec<CentralEntry>, ComponentError> {
    let mut cursor = central_offset;
    let mut entries = Vec::with_capacity(entry_count);
    let mut exact_names = HashSet::with_capacity(entry_count);
    let mut folded_names = HashSet::with_capacity(entry_count);

    for _ in 0..entry_count {
        if central_end.saturating_sub(cursor) < 46 {
            return Err(ComponentError::CentralDirectoryMismatch);
        }
        let fixed = slice_bounded(data, cursor, 46, central_end)?;
        if fixed[..4] != CENTRAL_SIGNATURE {
            return Err(ComponentError::InvalidZip);
        }

        let flags = u16_at(fixed, 8)?;
        let method_raw = u16_at(fixed, 10)?;
        let crc32 = u32_at(fixed, 16)?;
        let compressed_size = u32_at(fixed, 20)?;
        let uncompressed_size = u32_at(fixed, 24)?;
        let name_len = usize::from(u16_at(fixed, 28)?);
        let extra_len = usize::from(u16_at(fixed, 30)?);
        let comment_len = usize::from(u16_at(fixed, 32)?);
        let disk_start = u16_at(fixed, 34)?;
        let external_attributes = u32_at(fixed, 38)?;
        let local_offset = u32_at(fixed, 42)?;

        if disk_start == u16::MAX
            || compressed_size == u32::MAX
            || uncompressed_size == u32::MAX
            || local_offset == u32::MAX
        {
            return Err(ComponentError::Zip64Unsupported);
        }
        if disk_start != 0 {
            return Err(ComponentError::MultiDiskUnsupported);
        }
        if flags & (FLAG_ENCRYPTED | FLAG_STRONG_ENCRYPTION) != 0 {
            return Err(ComponentError::EncryptedEntry);
        }
        if flags & !ALLOWED_FLAGS != 0 {
            return Err(ComponentError::UnsupportedZipFlags);
        }
        let method = match method_raw {
            0 => CompressionMethod::Stored,
            8 => CompressionMethod::Deflated,
            _ => return Err(ComponentError::UnsupportedCompression),
        };

        let variable_len = name_len
            .checked_add(extra_len)
            .and_then(|length| length.checked_add(comment_len))
            .ok_or(ComponentError::CentralDirectoryMismatch)?;
        let record_end = cursor
            .checked_add(46)
            .and_then(|offset| offset.checked_add(variable_len))
            .ok_or(ComponentError::CentralDirectoryMismatch)?;
        if record_end > central_end {
            return Err(ComponentError::CentralDirectoryMismatch);
        }
        let name_bytes = &data[cursor + 46..cursor + 46 + name_len];
        let name = decode_filename(name_bytes, flags)?;

        let unix_mode = (external_attributes >> 16) & 0xf000;
        if unix_mode == 0x4000 || external_attributes & 0x10 != 0 || name.ends_with('/') {
            return Err(ComponentError::DirectoryEntry);
        }
        if unix_mode != 0 && unix_mode != 0x8000 || external_attributes & 0x08 != 0 {
            return Err(ComponentError::SpecialFileEntry);
        }

        validate_relative_path(&name, limits.max_path_bytes)?;
        if !exact_names.insert(name.clone()) || !folded_names.insert(name.to_lowercase()) {
            return Err(ComponentError::DuplicateArchiveEntry);
        }

        entries.push(CentralEntry {
            name,
            name_bytes: name_bytes.to_vec(),
            flags,
            method,
            crc32,
            compressed_size,
            uncompressed_size,
            local_offset: usize::try_from(local_offset).map_err(|_| ComponentError::InvalidZip)?,
            data_descriptor: flags & FLAG_DATA_DESCRIPTOR != 0,
        });
        cursor = record_end;
    }

    if cursor != central_end {
        return Err(ComponentError::CentralDirectoryMismatch);
    }
    Ok(entries)
}

fn parse_local_entries(
    data: &[u8],
    central_offset: usize,
    mut central: Vec<CentralEntry>,
) -> Result<Vec<ZipEntry>, ComponentError> {
    central.sort_by_key(|entry| entry.local_offset);
    let mut expected_offset = 0_usize;
    let mut entries = Vec::with_capacity(central.len());

    for entry in central {
        if entry.local_offset != expected_offset {
            return Err(ComponentError::NonContiguousArchive);
        }
        let fixed = slice_bounded(data, entry.local_offset, 30, central_offset)?;
        if fixed[..4] != LOCAL_SIGNATURE {
            return Err(ComponentError::LocalHeaderMismatch);
        }
        let local_flags = u16_at(fixed, 6)?;
        let local_method = u16_at(fixed, 8)?;
        let local_crc = u32_at(fixed, 14)?;
        let local_compressed = u32_at(fixed, 18)?;
        let local_uncompressed = u32_at(fixed, 22)?;
        let name_len = usize::from(u16_at(fixed, 26)?);
        let extra_len = usize::from(u16_at(fixed, 28)?);

        let expected_method = match entry.method {
            CompressionMethod::Stored => 0,
            CompressionMethod::Deflated => 8,
        };
        if local_flags != entry.flags || local_method != expected_method {
            return Err(ComponentError::LocalHeaderMismatch);
        }
        let local_name_start = entry
            .local_offset
            .checked_add(30)
            .ok_or(ComponentError::LocalHeaderMismatch)?;
        let local_name_end = local_name_start
            .checked_add(name_len)
            .ok_or(ComponentError::LocalHeaderMismatch)?;
        let local_name = data
            .get(local_name_start..local_name_end)
            .filter(|_| local_name_end <= central_offset)
            .ok_or(ComponentError::LocalHeaderMismatch)?;
        if local_name != entry.name_bytes {
            return Err(ComponentError::LocalHeaderMismatch);
        }

        if entry.data_descriptor {
            let local_sizes_match = (local_crc == 0 || local_crc == entry.crc32)
                && (local_compressed == 0 || local_compressed == entry.compressed_size)
                && (local_uncompressed == 0 || local_uncompressed == entry.uncompressed_size);
            if !local_sizes_match {
                return Err(ComponentError::LocalHeaderMismatch);
            }
        } else if local_crc != entry.crc32
            || local_compressed != entry.compressed_size
            || local_uncompressed != entry.uncompressed_size
        {
            return Err(ComponentError::LocalHeaderMismatch);
        }

        let data_start = local_name_end
            .checked_add(extra_len)
            .ok_or(ComponentError::MissingPayloadData)?;
        let data_end = data_start
            .checked_add(
                usize::try_from(entry.compressed_size)
                    .map_err(|_| ComponentError::MissingPayloadData)?,
            )
            .ok_or(ComponentError::MissingPayloadData)?;
        if data_end > central_offset || data_end > data.len() {
            return Err(ComponentError::MissingPayloadData);
        }

        let record_end = if entry.data_descriptor {
            validate_data_descriptor(data, data_end, central_offset, &entry)?
                .checked_add(data_end)
                .ok_or(ComponentError::DataDescriptorInvalid)?
        } else {
            data_end
        };
        if record_end > central_offset {
            return Err(ComponentError::DataDescriptorInvalid);
        }

        entries.push(ZipEntry {
            name: entry.name,
            method: entry.method,
            crc32: entry.crc32,
            compressed_size: u64::from(entry.compressed_size),
            uncompressed_size: u64::from(entry.uncompressed_size),
            data_start,
            data_end,
        });
        expected_offset = record_end;
    }

    if expected_offset != central_offset {
        return Err(ComponentError::NonContiguousArchive);
    }
    Ok(entries)
}

fn validate_data_descriptor(
    data: &[u8],
    offset: usize,
    central_offset: usize,
    entry: &CentralEntry,
) -> Result<usize, ComponentError> {
    let remaining = central_offset.saturating_sub(offset);
    if remaining < 12 || offset > data.len() {
        return Err(ComponentError::DataDescriptorInvalid);
    }
    let first = slice_bounded(data, offset, 4, central_offset)?;
    let (length, values_offset) = if first == DESCRIPTOR_SIGNATURE {
        if remaining < 16 {
            return Err(ComponentError::DataDescriptorInvalid);
        }
        (16, offset + 4)
    } else {
        (12, offset)
    };
    let values = slice_bounded(data, values_offset, 12, central_offset)?;
    if u32_at(values, 0)? != entry.crc32
        || u32_at(values, 4)? != entry.compressed_size
        || u32_at(values, 8)? != entry.uncompressed_size
    {
        return Err(ComponentError::DataDescriptorInvalid);
    }
    Ok(length)
}

fn decompress_deflate<F>(
    compressed: &[u8],
    declared_size: u64,
    max_output: u64,
    consume: &mut F,
) -> Result<(), ComponentError>
where
    F: FnMut(&[u8]) -> Result<(), ComponentError>,
{
    let mut decompressor = Decompress::new(false);
    let mut output = [0_u8; 32 * 1024];

    loop {
        let consumed = usize::try_from(decompressor.total_in())
            .map_err(|_| ComponentError::InvalidCompressionStream)?;
        if consumed > compressed.len() {
            return Err(ComponentError::InvalidCompressionStream);
        }
        let before_in = decompressor.total_in();
        let before_out = decompressor.total_out();
        let status = decompressor
            .decompress(&compressed[consumed..], &mut output, FlushDecompress::None)
            .map_err(|_| ComponentError::InvalidCompressionStream)?;
        let after_in = decompressor.total_in();
        let after_out = decompressor.total_out();
        let produced = usize::try_from(after_out - before_out)
            .map_err(|_| ComponentError::InvalidCompressionStream)?;
        if produced > 0 {
            let chunk = output
                .get(..produced)
                .ok_or(ComponentError::InvalidCompressionStream)?;
            if after_out > declared_size || after_out > max_output {
                return Err(ComponentError::SizeMismatch);
            }
            consume(chunk)?;
        }

        if status == Status::StreamEnd {
            if usize::try_from(after_in).map_err(|_| ComponentError::InvalidCompressionStream)?
                != compressed.len()
            {
                return Err(ComponentError::InvalidCompressionStream);
            }
            return Ok(());
        }
        if after_in == before_in && after_out == before_out {
            return Err(ComponentError::InvalidCompressionStream);
        }
    }
}

fn validate_compression_ratio(
    compressed_size: u64,
    uncompressed_size: u64,
    max_ratio: u64,
) -> Result<(), ComponentError> {
    if uncompressed_size == 0 {
        return Ok(());
    }
    let Some(maximum) = compressed_size.checked_mul(max_ratio) else {
        return Ok(());
    };
    if compressed_size == 0 || uncompressed_size > maximum {
        Err(ComponentError::CompressionRatioExceeded)
    } else {
        Ok(())
    }
}

fn find_eocd(data: &[u8]) -> Result<usize, ComponentError> {
    if data.len() < 22 {
        return Err(ComponentError::ZipTruncated);
    }
    let first_offsets = data.len().saturating_sub(22 + usize::from(u16::MAX));
    for offset in (first_offsets..=data.len() - 22).rev() {
        if data[offset..offset + 4] != EOCD_SIGNATURE {
            continue;
        }
        let comment_len = usize::from(u16_at(data, offset + 20)?);
        if offset
            .checked_add(22)
            .and_then(|value| value.checked_add(comment_len))
            == Some(data.len())
        {
            return Ok(offset);
        }
    }
    Err(ComponentError::InvalidZip)
}

fn decode_filename(bytes: &[u8], flags: u16) -> Result<String, ComponentError> {
    if flags & FLAG_UTF8 == 0 && bytes.iter().any(|byte| !byte.is_ascii()) {
        return Err(ComponentError::InvalidFilenameEncoding);
    }
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| ComponentError::InvalidFilenameEncoding)
}

fn slice(data: &[u8], offset: usize, length: usize) -> Result<&[u8], ComponentError> {
    let end = offset
        .checked_add(length)
        .ok_or(ComponentError::ZipTruncated)?;
    data.get(offset..end).ok_or(ComponentError::ZipTruncated)
}

fn slice_bounded(
    data: &[u8],
    offset: usize,
    length: usize,
    bound: usize,
) -> Result<&[u8], ComponentError> {
    let end = offset
        .checked_add(length)
        .ok_or(ComponentError::ZipTruncated)?;
    if end > bound || end > data.len() {
        return Err(ComponentError::ZipTruncated);
    }
    data.get(offset..end).ok_or(ComponentError::ZipTruncated)
}

fn u16_at(data: &[u8], offset: usize) -> Result<u16, ComponentError> {
    let bytes = slice(data, offset, 2)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32, ComponentError> {
    let bytes = slice(data, offset, 4)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}
