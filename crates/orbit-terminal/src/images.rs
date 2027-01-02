use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;

use crate::emulator::TerminalSize;
use crate::integration::TerminalPoint;

pub(crate) const MAX_IMAGE_PROTOCOL_BYTES: usize = 12 * 1024 * 1024;
pub(crate) const MAX_SIXEL_PAYLOAD_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_IMAGE_COUNT: usize = 32;
pub(crate) const MAX_IMAGE_STORAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_IMAGE_DIMENSION: u32 = 4096;
const MAX_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_SIXEL_DIMENSION: u32 = 2048;
const MAX_SIXEL_OPERATIONS: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalImageFormat {
    Png,
    Jpeg,
    Gif,
    WebP,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalImageProtocol {
    Kitty,
    Iterm2,
    Sixel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalImage {
    pub id: u64,
    pub protocol: TerminalImageProtocol,
    pub protocol_image_id: u32,
    pub placement_id: u32,
    pub format: TerminalImageFormat,
    pub bytes: Arc<[u8]>,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub display_columns: Option<u16>,
    pub display_rows: Option<u16>,
    pub display_width_px: Option<u32>,
    pub display_height_px: Option<u32>,
    pub anchor: TerminalPoint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TerminalImageOp {
    Insert(TerminalImage),
    Delete {
        protocol: TerminalImageProtocol,
        protocol_image_id: u32,
        placement_id: u32,
    },
}

#[derive(Debug, Clone)]
struct ImageData {
    format: TerminalImageFormat,
    bytes: Arc<[u8]>,
    width: u32,
    height: u32,
}

#[derive(Debug, Clone)]
struct KittyChunk {
    control: KittyControl,
    data: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
struct KittyControl {
    action: u8,
    format: u32,
    source_width: u32,
    source_height: u32,
    columns: u32,
    rows: u32,
    image_id: u32,
    placement_id: u32,
    more: bool,
}

impl Default for KittyControl {
    fn default() -> Self {
        Self {
            action: b'T',
            format: 32,
            source_width: 0,
            source_height: 0,
            columns: 0,
            rows: 0,
            image_id: 0,
            placement_id: 0,
            more: false,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct KittyGraphicsState {
    in_flight: Option<KittyChunk>,
    transmitted: HashMap<u32, ImageData>,
    last_image_id: u32,
}

impl KittyGraphicsState {
    fn clear_pending(&mut self) {
        self.in_flight = None;
    }
}

pub(crate) fn finish_kitty_apc(
    payload: &[u8],
    state: &mut KittyGraphicsState,
    cursor: TerminalPoint,
    next_id: &mut u64,
) -> Option<TerminalImageOp> {
    let body = payload.strip_prefix(b"G")?;
    let (control_bytes, encoded) = match body.iter().position(|byte| *byte == b';') {
        Some(index) => (&body[..index], &body[index + 1..]),
        None => (body, &[][..]),
    };
    let control = parse_kitty_control(control_bytes)?;
    let decoded = decode_base64(encoded)?;
    if decoded.len() > MAX_IMAGE_PROTOCOL_BYTES {
        state.clear_pending();
        return None;
    }

    let complete = if state.in_flight.is_some() || control.more {
        let pending = state.in_flight.get_or_insert_with(|| KittyChunk {
            control,
            data: Vec::new(),
        });
        pending.control.more = control.more;
        pending.data.extend_from_slice(&decoded);
        if pending.data.len() > MAX_IMAGE_PROTOCOL_BYTES {
            state.clear_pending();
            return None;
        }
        if control.more {
            return None;
        }
        state.in_flight.take()
    } else {
        Some(KittyChunk {
            control,
            data: decoded,
        })
    }?;

    finalize_kitty(complete, state, cursor, next_id)
}

fn parse_kitty_control(bytes: &[u8]) -> Option<KittyControl> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut control = KittyControl::default();
    for field in text.split(',').filter(|field| !field.is_empty()) {
        let (key, value) = field.split_once('=')?;
        let mut key_chars = key.chars();
        let key = key_chars.next()?;
        if key_chars.next().is_some() {
            return None;
        }
        match key {
            'a' => control.action = *value.as_bytes().first()?,
            'f' => control.format = value.parse().ok()?,
            's' => control.source_width = value.parse().ok()?,
            'v' => control.source_height = value.parse().ok()?,
            'c' => control.columns = value.parse().ok()?,
            'r' => control.rows = value.parse().ok()?,
            'i' => control.image_id = value.parse().ok()?,
            'p' => control.placement_id = value.parse().ok()?,
            'm' => control.more = value == "1",
            't' => {
                if value != "d" {
                    return None;
                }
            }
            'o' | 'q' => {}
            _ => {}
        }
    }
    Some(control)
}

fn finalize_kitty(
    chunk: KittyChunk,
    state: &mut KittyGraphicsState,
    cursor: TerminalPoint,
    next_id: &mut u64,
) -> Option<TerminalImageOp> {
    let mut control = chunk.control;
    if control.action == b'd' {
        let placement_id = control.placement_id;
        let protocol_image_id = control.image_id;
        if protocol_image_id != 0 && placement_id == 0 {
            state.transmitted.remove(&protocol_image_id);
        }
        return Some(TerminalImageOp::Delete {
            protocol: TerminalImageProtocol::Kitty,
            protocol_image_id,
            placement_id,
        });
    }

    if control.action == b'p' {
        let key = if control.image_id != 0 {
            control.image_id
        } else {
            state.last_image_id
        };
        let image = state.transmitted.get(&key)?.clone();
        return Some(TerminalImageOp::Insert(TerminalImage {
            id: allocate_image_id(next_id)?,
            protocol: TerminalImageProtocol::Kitty,
            protocol_image_id: control.image_id,
            placement_id: control.placement_id,
            format: image.format,
            bytes: image.bytes,
            pixel_width: image.width,
            pixel_height: image.height,
            display_columns: positive_u16(control.columns),
            display_rows: positive_u16(control.rows),
            display_width_px: None,
            display_height_px: None,
            anchor: cursor,
        }));
    }

    if control.action != b't' && control.action != b'T' {
        return None;
    }
    let image = decode_kitty_image(&control, &chunk.data)?;
    if control.image_id != 0 {
        state.transmitted.insert(control.image_id, image.clone());
        state.last_image_id = control.image_id;
        if state.transmitted.len() > MAX_IMAGE_COUNT {
            state.transmitted.clear();
            state.transmitted.insert(control.image_id, image.clone());
        }
    }
    if control.action == b't' {
        return None;
    }
    control.columns = control.columns.min(u32::from(u16::MAX));
    control.rows = control.rows.min(u32::from(u16::MAX));
    Some(TerminalImageOp::Insert(TerminalImage {
        id: allocate_image_id(next_id)?,
        protocol: TerminalImageProtocol::Kitty,
        protocol_image_id: control.image_id,
        placement_id: control.placement_id,
        format: image.format,
        bytes: image.bytes,
        pixel_width: image.width,
        pixel_height: image.height,
        display_columns: positive_u16(control.columns),
        display_rows: positive_u16(control.rows),
        display_width_px: None,
        display_height_px: None,
        anchor: cursor,
    }))
}

fn decode_kitty_image(control: &KittyControl, data: &[u8]) -> Option<ImageData> {
    match control.format {
        100 => {
            let (format, width, height) = inspect_image(data)?;
            Some(ImageData {
                format,
                bytes: Arc::from(data.to_vec().into_boxed_slice()),
                width,
                height,
            })
        }
        24 | 32 => {
            let width = control.source_width;
            let height = control.source_height;
            validate_dimensions(width, height)?;
            let channels = if control.format == 24 { 3usize } else { 4usize };
            let expected = usize::try_from(u64::from(width) * u64::from(height))
                .ok()?
                .checked_mul(channels)?;
            if data.len() < expected || data.len() > MAX_IMAGE_BYTES {
                return None;
            }
            let mut rgba = Vec::with_capacity(
                usize::try_from(u64::from(width) * u64::from(height))
                    .ok()?
                    .checked_mul(4)?,
            );
            for pixel in data[..expected].chunks_exact(channels) {
                rgba.extend_from_slice(&pixel[..3]);
                rgba.push(if channels == 4 { pixel[3] } else { 255 });
            }
            let encoded = encode_rgba_png(width, height, &rgba)?;
            Some(ImageData {
                format: TerminalImageFormat::Png,
                bytes: Arc::from(encoded.into_boxed_slice()),
                width,
                height,
            })
        }
        _ => None,
    }
}

pub(crate) fn parse_iterm_osc(
    payload: &[u8],
    cursor: TerminalPoint,
    size: TerminalSize,
    next_id: &mut u64,
) -> Option<TerminalImageOp> {
    let text = std::str::from_utf8(payload).ok()?;
    let rest = text.strip_prefix("1337;File=")?;
    let (parameters, encoded) = rest.split_once(':')?;
    let mut inline = false;
    let mut width = None;
    let mut height = None;
    for field in parameters.split(';') {
        let Some((key, value)) = field.split_once('=') else {
            continue;
        };
        match key {
            "inline" => inline = value == "1",
            "width" => width = parse_iterm_dimension(value, size.cols, true),
            "height" => height = parse_iterm_dimension(value, size.rows, false),
            _ => {}
        }
    }
    if !inline {
        return None;
    }
    let bytes = decode_base64(encoded.as_bytes())?;
    let (format, pixel_width, pixel_height) = inspect_image(&bytes)?;
    let image_id = allocate_image_id(next_id)?;
    let (display_columns, display_width_px) = split_iterm_dimension(width);
    let (display_rows, display_height_px) = split_iterm_dimension(height);
    Some(TerminalImageOp::Insert(TerminalImage {
        id: image_id,
        protocol: TerminalImageProtocol::Iterm2,
        protocol_image_id: 0,
        placement_id: 0,
        format,
        bytes: Arc::from(bytes.into_boxed_slice()),
        pixel_width,
        pixel_height,
        display_columns,
        display_rows,
        display_width_px,
        display_height_px,
        anchor: cursor,
    }))
}

#[derive(Debug, Clone, Copy)]
enum ItermDimension {
    Cells(u16),
    Pixels(u32),
}

fn parse_iterm_dimension(
    value: &str,
    terminal_dimension: u16,
    columns: bool,
) -> Option<ItermDimension> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("auto") {
        return None;
    }
    if let Some(percent) = value.strip_suffix('%') {
        let percent = percent.parse::<u32>().ok()?.min(1000);
        let cells = u32::from(terminal_dimension)
            .saturating_mul(percent)
            .saturating_add(99)
            / 100;
        return Some(ItermDimension::Cells(
            cells.clamp(1, u32::from(u16::MAX)) as u16
        ));
    }
    if let Some(pixels) = value
        .strip_suffix("px")
        .or_else(|| value.strip_suffix("PX"))
    {
        return pixels
            .parse::<u32>()
            .ok()
            .filter(|pixels| *pixels > 0 && *pixels <= MAX_IMAGE_DIMENSION)
            .map(ItermDimension::Pixels);
    }
    let _ = columns;
    value
        .parse::<u16>()
        .ok()
        .filter(|cells| *cells > 0)
        .map(ItermDimension::Cells)
}

fn split_iterm_dimension(dimension: Option<ItermDimension>) -> (Option<u16>, Option<u32>) {
    match dimension {
        Some(ItermDimension::Cells(cells)) => (Some(cells), None),
        Some(ItermDimension::Pixels(pixels)) => (None, Some(pixels)),
        None => (None, None),
    }
}

pub(crate) fn parse_sixel_dcs(
    payload: &[u8],
    cursor: TerminalPoint,
    next_id: &mut u64,
) -> Option<TerminalImageOp> {
    let q_index = payload.iter().take(64).position(|byte| *byte == b'q')?;
    if payload[..q_index]
        .iter()
        .any(|byte| !byte.is_ascii_digit() && *byte != b';')
    {
        return None;
    }
    let data = &payload[q_index + 1..];
    let (width, height, rgba) = decode_sixel(data)?;
    let encoded = encode_rgba_png(width, height, &rgba)?;
    let image_id = allocate_image_id(next_id)?;
    Some(TerminalImageOp::Insert(TerminalImage {
        id: image_id,
        protocol: TerminalImageProtocol::Sixel,
        protocol_image_id: 0,
        placement_id: 0,
        format: TerminalImageFormat::Png,
        bytes: Arc::from(encoded.into_boxed_slice()),
        pixel_width: width,
        pixel_height: height,
        display_columns: None,
        display_rows: None,
        display_width_px: None,
        display_height_px: None,
        anchor: cursor,
    }))
}

#[derive(Debug, Clone, Copy)]
struct SixelOperation {
    x: u16,
    y: u16,
    color: [u8; 4],
}

fn decode_sixel(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut palette = default_sixel_palette();
    let mut operations = Vec::new();
    let mut current_color = 0usize;
    let mut x = 0u32;
    let mut band = 0u32;
    let mut declared_width = 0u32;
    let mut declared_height = 0u32;
    let mut index = 0usize;

    while index < data.len() {
        match data[index] {
            b'\r' | b'\n' => index += 1,
            b'"' => {
                index += 1;
                let _pan = parse_sixel_number(data, &mut index, 1);
                consume_optional_separator(data, &mut index, b';');
                let _pad = parse_sixel_number(data, &mut index, 1);
                consume_optional_separator(data, &mut index, b';');
                declared_width = parse_sixel_number(data, &mut index, 0).min(MAX_SIXEL_DIMENSION);
                consume_optional_separator(data, &mut index, b';');
                declared_height = parse_sixel_number(data, &mut index, 0).min(MAX_SIXEL_DIMENSION);
            }
            b'#' => {
                index += 1;
                let register = parse_sixel_number(data, &mut index, 0) as usize;
                if register >= palette.len() {
                    palette[register % palette.len()] = [128, 128, 128];
                    current_color = register % palette.len();
                } else {
                    current_color = register;
                }
                if data.get(index) == Some(&b';') {
                    index += 1;
                    let mode = parse_sixel_number(data, &mut index, 0);
                    if data.get(index) == Some(&b';') {
                        index += 1;
                    }
                    let first = parse_sixel_number(data, &mut index, 0).min(360);
                    consume_optional_separator(data, &mut index, b';');
                    let second = parse_sixel_number(data, &mut index, 0).min(100);
                    consume_optional_separator(data, &mut index, b';');
                    let third = parse_sixel_number(data, &mut index, 0).min(100);
                    palette[current_color] = match mode {
                        1 => hls_to_rgb(first as f32, second as f32 / 100., third as f32 / 100.),
                        _ => {
                            let red = (first * 255 / 100).min(255) as u8;
                            let green = (second * 255 / 100).min(255) as u8;
                            let blue = (third * 255 / 100).min(255) as u8;
                            [red, green, blue]
                        }
                    };
                }
            }
            b'!' => {
                index += 1;
                let repeat = parse_sixel_number(data, &mut index, 1).clamp(1, MAX_SIXEL_DIMENSION);
                let Some(byte) = data.get(index).copied() else {
                    break;
                };
                index += 1;
                draw_sixel_run(
                    byte,
                    repeat,
                    &mut x,
                    band,
                    palette[current_color],
                    &mut operations,
                )?;
            }
            b'$' => {
                x = 0;
                index += 1;
            }
            b'-' => {
                x = 0;
                band = band.checked_add(1)?;
                if band.saturating_mul(6) > MAX_SIXEL_DIMENSION {
                    return None;
                }
                index += 1;
            }
            byte @ 0x3f..=0x7e => {
                draw_sixel_run(
                    byte,
                    1,
                    &mut x,
                    band,
                    palette[current_color],
                    &mut operations,
                )?;
                index += 1;
            }
            _ => index += 1,
        }
    }

    let operation_width = operations
        .iter()
        .map(|op| u32::from(op.x) + 1)
        .max()
        .unwrap_or(0);
    let operation_height = operations
        .iter()
        .map(|op| u32::from(op.y) + 1)
        .max()
        .unwrap_or(0);
    let width = declared_width.max(operation_width);
    let height = declared_height.max(operation_height);
    if width == 0
        || height == 0
        || width > MAX_SIXEL_DIMENSION
        || height > MAX_SIXEL_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return None;
    }
    let mut rgba = vec![0u8; usize::try_from(u64::from(width) * u64::from(height)).ok()? * 4];
    for operation in operations {
        let x = usize::from(operation.x);
        let y = usize::from(operation.y);
        if x >= width as usize || y >= height as usize {
            continue;
        }
        let offset = (y * width as usize + x) * 4;
        rgba[offset..offset + 4].copy_from_slice(&operation.color);
    }
    Some((width, height, rgba))
}

fn draw_sixel_run(
    byte: u8,
    repeat: u32,
    x: &mut u32,
    band: u32,
    color: [u8; 3],
    operations: &mut Vec<SixelOperation>,
) -> Option<()> {
    if !(0x3f..=0x7e).contains(&byte) {
        return Some(());
    }
    let bits = byte - 0x3f;
    let end = x.checked_add(repeat)?;
    if end > MAX_SIXEL_DIMENSION {
        return None;
    }
    for offset in 0..repeat {
        let pixel_x = x.checked_add(offset)?;
        for bit in 0..6u8 {
            if bits & (1 << bit) == 0 {
                continue;
            }
            let pixel_y = band.checked_mul(6)?.checked_add(u32::from(bit))?;
            if pixel_y >= MAX_SIXEL_DIMENSION {
                return None;
            }
            if operations.len() >= MAX_SIXEL_OPERATIONS {
                return None;
            }
            operations.push(SixelOperation {
                x: u16::try_from(pixel_x).ok()?,
                y: u16::try_from(pixel_y).ok()?,
                color: [color[0], color[1], color[2], 255],
            });
        }
    }
    *x = end;
    Some(())
}

fn parse_sixel_number(data: &[u8], index: &mut usize, default: u32) -> u32 {
    let start = *index;
    let mut value = 0u32;
    while let Some(byte) = data.get(*index)
        && byte.is_ascii_digit()
    {
        value = value
            .saturating_mul(10)
            .saturating_add(u32::from(*byte - b'0'));
        *index += 1;
    }
    if *index == start { default } else { value }
}

fn consume_optional_separator(data: &[u8], index: &mut usize, separator: u8) {
    if data.get(*index) == Some(&separator) {
        *index += 1;
    }
}

fn default_sixel_palette() -> [[u8; 3]; 256] {
    let mut palette = [[128u8; 3]; 256];
    let ansi = [
        [0, 0, 0],
        [205, 49, 49],
        [13, 188, 121],
        [229, 229, 16],
        [36, 114, 200],
        [188, 63, 188],
        [17, 168, 205],
        [229, 229, 229],
        [102, 102, 102],
        [241, 76, 76],
        [35, 209, 139],
        [245, 245, 67],
        [59, 142, 234],
        [214, 112, 214],
        [41, 184, 219],
        [255, 255, 255],
    ];
    palette[..16].copy_from_slice(&ansi);
    for (index, slot) in palette.iter_mut().enumerate().take(232).skip(16) {
        let value = index - 16;
        let red = value / 36;
        let green = (value % 36) / 6;
        let blue = value % 6;
        let level = |channel: usize| {
            if channel == 0 {
                0
            } else {
                (55 + channel * 40) as u8
            }
        };
        *slot = [level(red), level(green), level(blue)];
    }
    for (index, slot) in palette.iter_mut().enumerate().skip(232) {
        let gray = (8 + (index - 232) * 10) as u8;
        *slot = [gray, gray, gray];
    }
    palette
}

fn hls_to_rgb(hue: f32, lightness: f32, saturation: f32) -> [u8; 3] {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let sector = (hue / 60.0).rem_euclid(6.0);
    let intermediate = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
    let (red, green, blue) = match sector as u8 {
        0 => (chroma, intermediate, 0.0),
        1 => (intermediate, chroma, 0.0),
        2 => (0.0, chroma, intermediate),
        3 => (0.0, intermediate, chroma),
        4 => (intermediate, 0.0, chroma),
        _ => (chroma, 0.0, intermediate),
    };
    let offset = lightness - chroma / 2.0;
    [
        ((red + offset).clamp(0.0, 1.0) * 255.0).round() as u8,
        ((green + offset).clamp(0.0, 1.0) * 255.0).round() as u8,
        ((blue + offset).clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn allocate_image_id(next_id: &mut u64) -> Option<u64> {
    let id = (*next_id).max(1);
    *next_id = id.checked_add(1)?;
    Some(id)
}

fn positive_u16(value: u32) -> Option<u16> {
    (value > 0).then_some(value.min(u32::from(u16::MAX)) as u16)
}

fn decode_base64(bytes: &[u8]) -> Option<Vec<u8>> {
    let compact = bytes
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect::<Vec<_>>();
    base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .or_else(|_| {
            let mut padded = compact;
            while padded.len() % 4 != 0 {
                padded.push(b'=');
            }
            base64::engine::general_purpose::STANDARD.decode(padded)
        })
        .ok()
        .filter(|decoded| decoded.len() <= MAX_IMAGE_BYTES)
}

fn validate_dimensions(width: u32, height: u32) -> Option<()> {
    if width == 0
        || height == 0
        || width > MAX_IMAGE_DIMENSION
        || height > MAX_IMAGE_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return None;
    }
    Some(())
}

fn inspect_image(bytes: &[u8]) -> Option<(TerminalImageFormat, u32, u32)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() >= 24 {
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        validate_dimensions(width, height)?;
        return Some((TerminalImageFormat::Png, width, height));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        if bytes.len() < 10 {
            return None;
        }
        let width = u32::from(u16::from_le_bytes(bytes[6..8].try_into().ok()?));
        let height = u32::from(u16::from_le_bytes(bytes[8..10].try_into().ok()?));
        validate_dimensions(width, height)?;
        return Some((TerminalImageFormat::Gif, width, height));
    }
    if bytes.starts_with(b"\xff\xd8") {
        let (width, height) = jpeg_dimensions(bytes)?;
        validate_dimensions(width, height)?;
        return Some((TerminalImageFormat::Jpeg, width, height));
    }
    if bytes.len() >= 30
        && bytes.starts_with(b"RIFF")
        && &bytes[8..12] == b"WEBP"
        && &bytes[12..16] == b"VP8X"
    {
        let width =
            1 + u32::from(bytes[24]) + (u32::from(bytes[25]) << 8) + (u32::from(bytes[26]) << 16);
        let height =
            1 + u32::from(bytes[27]) + (u32::from(bytes[28]) << 8) + (u32::from(bytes[29]) << 16);
        validate_dimensions(width, height)?;
        return Some((TerminalImageFormat::WebP, width, height));
    }
    None
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut index = 2usize;
    while index + 4 <= bytes.len() {
        while bytes.get(index) == Some(&0xff) {
            index += 1;
        }
        let marker = *bytes.get(index)?;
        index += 1;
        if marker == 0xd9 || marker == 0xda {
            return None;
        }
        if (0xd0..=0xd8).contains(&marker) || marker == 0x01 {
            continue;
        }
        let length = usize::from(u16::from_be_bytes(
            bytes.get(index..index + 2)?.try_into().ok()?,
        ));
        if length < 2 || index.checked_add(length)? > bytes.len() {
            return None;
        }
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) {
            if length < 7 {
                return None;
            }
            let height = u32::from(u16::from_be_bytes(
                bytes.get(index + 3..index + 5)?.try_into().ok()?,
            ));
            let width = u32::from(u16::from_be_bytes(
                bytes.get(index + 5..index + 7)?.try_into().ok()?,
            ));
            return Some((width, height));
        }
        index = index.checked_add(length)?;
    }
    None
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    validate_dimensions(width, height)?;
    let expected = usize::try_from(u64::from(width) * u64::from(height))
        .ok()?
        .checked_mul(4)?;
    if rgba.len() != expected {
        return None;
    }
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    (output.len() <= MAX_IMAGE_BYTES).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE_PIXEL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

    fn next_id() -> u64 {
        1
    }

    #[test]
    fn iterm2_inline_png_parses_cell_and_percent_dimensions() {
        let payload = format!("1337;File=inline=1;width=4;height=50%:{ONE_PIXEL_PNG}");
        let mut id = next_id();
        let operation = parse_iterm_osc(
            payload.as_bytes(),
            TerminalPoint { line: 7, column: 3 },
            TerminalSize::new(80, 24).expect("size"),
            &mut id,
        )
        .expect("iTerm2 image");
        let TerminalImageOp::Insert(image) = operation else {
            panic!("expected image insertion");
        };
        assert_eq!(image.protocol, TerminalImageProtocol::Iterm2);
        assert_eq!(image.format, TerminalImageFormat::Png);
        assert_eq!((image.pixel_width, image.pixel_height), (1, 1));
        assert_eq!(image.display_columns, Some(4));
        assert_eq!(image.display_rows, Some(12));
        assert_eq!(image.anchor.line, 7);
        assert_eq!(image.anchor.column, 3);

        let non_inline = format!("1337;File=inline=0:{ONE_PIXEL_PNG}");
        assert!(
            parse_iterm_osc(
                non_inline.as_bytes(),
                TerminalPoint::default(),
                TerminalSize::default(),
                &mut id,
            )
            .is_none()
        );
    }

    #[test]
    fn kitty_chunked_rgba_is_encoded_png_and_can_be_deleted() {
        let rgba = [255, 0, 0, 255, 0, 255, 0, 255];
        let encoded = base64::engine::general_purpose::STANDARD.encode(rgba);
        let split = encoded.len() / 2 / 4 * 4;
        let first = format!("Gf=32,s=2,v=1,a=T,i=9,p=2,c=4,m=1;{}", &encoded[..split]);
        let second = format!("Gm=0;{}", &encoded[split..]);
        let mut state = KittyGraphicsState::default();
        let mut id = next_id();
        assert!(
            finish_kitty_apc(
                first.as_bytes(),
                &mut state,
                TerminalPoint::default(),
                &mut id,
            )
            .is_none()
        );
        let operation = finish_kitty_apc(
            second.as_bytes(),
            &mut state,
            TerminalPoint { line: 2, column: 1 },
            &mut id,
        )
        .expect("kitty image");
        let TerminalImageOp::Insert(image) = operation else {
            panic!("expected image insertion");
        };
        assert_eq!(image.protocol, TerminalImageProtocol::Kitty);
        assert_eq!(image.format, TerminalImageFormat::Png);
        assert_eq!((image.pixel_width, image.pixel_height), (2, 1));
        assert_eq!(image.display_columns, Some(4));
        assert_eq!(image.protocol_image_id, 9);
        assert_eq!(image.placement_id, 2);
        let (format, width, height) = inspect_image(&image.bytes).expect("encoded PNG");
        assert_eq!(format, TerminalImageFormat::Png);
        assert_eq!((width, height), (2, 1));

        let operation = finish_kitty_apc(
            b"Ga=d,i=9,p=2",
            &mut state,
            TerminalPoint::default(),
            &mut id,
        )
        .expect("kitty delete");
        assert_eq!(
            operation,
            TerminalImageOp::Delete {
                protocol: TerminalImageProtocol::Kitty,
                protocol_image_id: 9,
                placement_id: 2,
            }
        );
    }

    #[test]
    fn sixel_raster_attributes_palette_and_repeats_decode_to_png() {
        let mut id = next_id();
        let operation = parse_sixel_dcs(
            b"q\"1;1;2;6#2;2;100;0;0#2~@",
            TerminalPoint { line: 1, column: 2 },
            &mut id,
        )
        .expect("sixel image");
        let TerminalImageOp::Insert(image) = operation else {
            panic!("expected image insertion");
        };
        assert_eq!(image.protocol, TerminalImageProtocol::Sixel);
        assert_eq!(image.format, TerminalImageFormat::Png);
        assert_eq!((image.pixel_width, image.pixel_height), (2, 6));
        let (_, width, height) = inspect_image(&image.bytes).expect("encoded PNG");
        assert_eq!((width, height), (2, 6));
    }

    #[test]
    fn image_inspection_rejects_unknown_and_excessive_dimensions() {
        assert!(inspect_image(b"not-an-image").is_none());
        let mut oversized_png = b"\x89PNG\r\n\x1a\n".to_vec();
        oversized_png.extend_from_slice(&[0u8; 8]);
        oversized_png.extend_from_slice(&5000u32.to_be_bytes());
        oversized_png.extend_from_slice(&5000u32.to_be_bytes());
        assert!(inspect_image(&oversized_png).is_none());
        assert!(decode_base64(b"!!!!").is_none());
    }
}
