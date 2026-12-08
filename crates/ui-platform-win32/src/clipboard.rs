//! The system clipboard: the Windows formats each engine content kind becomes, and back.
//!
//! Windows pastes a format, not a MIME type, and the applications that read a picture want a
//! DIB while a browser takes the PNG, so one payload is offered as several formats at once.
//! A read walks the same table backwards: the formats present become MIME types, and a DIB
//! becomes a PNG because the app reads one picture MIME whichever application copied it.

use image::ImageEncoder;
use ui_core::input::clipboard::ClipboardContent;
use ui_platform::transfer::{Selection, SelectionReader};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{BI_BITFIELDS, BI_RGB, BITMAPINFOHEADER, BITMAPV5HEADER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_TEXT, CF_UNICODETEXT};
use windows::Win32::UI::Shell::{DROPFILES, DragQueryFileW, HDROP};
use windows::core::PCWSTR;

/// Put `content` on the clipboard, replacing what was there.
///
/// False when no Windows format carries the payload, or when the clipboard refused it.
pub(crate) fn write(owner: Option<HWND>, content: &ClipboardContent) -> bool {
    let Some(formats) = formats(content) else {
        return false;
    };
    unsafe {
        if OpenClipboard(owner).is_err() {
            return false;
        }
        let mut stored = false;
        if EmptyClipboard().is_ok() {
            stored = true;
            // Every format is offered: the shell refusing one must not cost the others.
            for (format, bytes) in formats {
                stored &= store(format, &bytes);
            }
        }
        // Closing is the copy's real commit; a failure leaves the old clipboard intact.
        let _ = CloseClipboard();
        stored
    }
}

pub(crate) fn read_text(
    owner: Option<HWND>,
) -> Result<Option<String>, ui_platform::clipboard::ClipboardReadError> {
    use ui_platform::clipboard::ClipboardReadError;
    unsafe {
        OpenClipboard(owner).map_err(|error| ClipboardReadError::Transfer(error.to_string()))?;
        let result = if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_ok() {
            clipboard_text()
                .map(Some)
                .ok_or_else(|| ClipboardReadError::Transfer("invalid clipboard text".into()))
        } else {
            Ok(None)
        };
        let closed =
            CloseClipboard().map_err(|error| ClipboardReadError::Transfer(error.to_string()));
        closed.and(result)
    }
}

/// The clipboard as a paste: a file list first, then a picture, then text.
///
/// One open covers the whole decision, so a copy arriving between the availability test and
/// the read cannot hand over a format the other side never offered.
pub(crate) fn read_paste(owner: Option<HWND>) -> Option<ClipboardContent> {
    unsafe {
        if OpenClipboard(owner).is_err() {
            return None;
        }
        let content = if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() {
            clipboard_paths().map(|paths| ClipboardContent::Files {
                paths: paths.into_iter().map(std::path::PathBuf::from).collect(),
                effect: clipboard_effect(),
            })
        } else if registered("PNG").is_some_and(|format| registered_available(format))
            || IsClipboardFormatAvailable(CF_DIBV5.0 as u32).is_ok()
            || IsClipboardFormatAvailable(CF_DIB.0 as u32).is_ok()
        {
            clipboard_picture().map(|data| ClipboardContent::Bytes {
                mime: "image/png".to_owned(),
                data: std::sync::Arc::new(data),
            })
        } else {
            clipboard_text().map(ClipboardContent::Text)
        };
        let _ = CloseClipboard();
        content
    }
}

/// Whether the clipboard has `format`; the caller already holds it open.
fn registered_available(format: u32) -> bool {
    unsafe { IsClipboardFormatAvailable(format).is_ok() }
}

/// The effect a copied file list asks for: cut is `DROPEFFECT_MOVE`, everything else copies.
fn clipboard_effect() -> ui_core::DropEffect {
    let cut = registered("Preferred DropEffect")
        .and_then(block)
        .and_then(|bytes| {
            bytes
                .get(..4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        })
        .is_some_and(|effect| effect & 0x2 != 0);
    if cut {
        ui_core::DropEffect::Move
    } else {
        ui_core::DropEffect::Copy
    }
}

/// The system clipboard as the engine's selection reader, for a command that pastes.
///
/// Windows copies its formats in whole rather than holding them for a peer to pull, so a
/// read finishes inside the call that starts it; `poll` only hands over what was copied.
/// The payload is held until `poll` takes it, because the command answers between turns.
#[derive(Default)]
pub(crate) struct ClipboardReader {
    pending: Option<Selection>,
}

impl SelectionReader for ClipboardReader {
    fn offers(&self) -> Vec<String> {
        let formats = clipboard_formats();
        mimes(&formats).into_iter().map(str::to_owned).collect()
    }

    fn read(&mut self, mime: &str) -> bool {
        let Some(data) = read_payload(mime) else {
            return false;
        };
        self.pending = Some(Selection {
            mime: mime.to_owned(),
            data,
        });
        true
    }

    fn poll(&mut self) -> Option<Selection> {
        self.pending.take()
    }
}

/// The clipboard's bytes for one MIME, converted from the Windows format that carries it.
///
/// One open covers the whole conversion: the block belongs to the application that copied
/// it, and a copy arriving between two opens would mix two payloads.
fn read_payload(mime: &str) -> Option<Vec<u8>> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let payload = match mime {
            "text/uri-list" => clipboard_paths().map(|paths| uri_bytes(&paths)),
            "image/png" => clipboard_picture(),
            "text/plain" => clipboard_text().map(String::into_bytes),
            _ => None,
        };
        let _ = CloseClipboard();
        payload
    }
}

/// Every format the clipboard currently holds, in the order it lists them.
fn clipboard_formats() -> Vec<u32> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return Vec::new();
        }
        let mut formats = Vec::new();
        let mut format = EnumClipboardFormats(0);
        while format != 0 {
            formats.push(format);
            format = EnumClipboardFormats(format);
        }
        let _ = CloseClipboard();
        formats
    }
}

/// The MIME types those Windows formats offer, most specific first.
///
/// A picture is one MIME however many formats carry it: an application that writes both
/// `"PNG"` and a DIB copied one picture, and `read` decides which of them to hand over.
fn mimes(formats: &[u32]) -> Vec<&'static str> {
    let has = |format: u32| formats.contains(&format);
    let mut found = Vec::new();
    if has(CF_HDROP.0 as u32) {
        found.push("text/uri-list");
    }
    if registered("PNG").is_some_and(has) || has(CF_DIBV5.0 as u32) || has(CF_DIB.0 as u32) {
        found.push("image/png");
    }
    if has(CF_UNICODETEXT.0 as u32) {
        found.push("text/plain");
    }
    found
}

/// The paths a `CF_HDROP` block names, read by the shell, which owns that format's layout.
fn clipboard_paths() -> Option<Vec<String>> {
    unsafe {
        let handle = GetClipboardData(CF_HDROP.0 as u32).ok()?;
        let drop = HDROP(handle.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let mut paths = Vec::with_capacity(count as usize);
        for index in 0..count {
            let length = DragQueryFileW(drop, index, None) as usize;
            let mut buffer = vec![0u16; length + 1];
            DragQueryFileW(drop, index, Some(&mut buffer));
            paths.push(String::from_utf16_lossy(&buffer[..length]));
        }
        // A block that names no path is not a file list, whatever else it holds.
        (!paths.is_empty()).then_some(paths)
    }
}

/// The clipboard's picture as PNG: `"PNG"` already is one, and a DIB is decoded into one.
fn clipboard_picture() -> Option<Vec<u8>> {
    if let Some(png) = registered("PNG").and_then(block) {
        return Some(png);
    }
    let dib = block(CF_DIBV5.0 as u32).or_else(|| block(CF_DIB.0 as u32))?;
    match dib_to_png(&dib) {
        Ok(png) => Some(png),
        Err(error) => {
            // The command asked for a picture and cannot have it; say why it could not.
            log::warn!("ui-platform-win32: {error}");
            None
        }
    }
}

/// Decode a device-independent bitmap, header first and no file header, into PNG bytes.
///
/// The block gets the `BITMAPFILEHEADER` Windows leaves off, because that header is where a
/// BMP reader learns where the pixels start. Nothing is copied twice: the DIB's own header,
/// masks and palette follow the fourteen bytes prepended to them.
fn dib_to_png(dib: &[u8]) -> Result<Vec<u8>, String> {
    let pixels = dib_pixels(dib).ok_or("the copied bitmap does not begin with a bitmap header")?;
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(
        &u32::try_from(14 + dib.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    bmp.extend_from_slice(&[0; 4]);
    let pixels = u32::try_from(14 + pixels).unwrap_or(u32::MAX);
    bmp.extend_from_slice(&pixels.to_le_bytes());
    bmp.extend_from_slice(dib);
    let decoder = image::codecs::bmp::BmpDecoder::new(std::io::Cursor::new(bmp))
        .map_err(|error| format!("the copied bitmap does not decode: {error}"))?;
    let image = image::DynamicImage::from_decoder(decoder)
        .map_err(|error| format!("the copied bitmap does not decode: {error}"))?
        .into_rgba8();
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|error| format!("the copied bitmap does not encode as PNG: {error}"))?;
    Ok(png)
}

/// Where the DIB's pixels start: after its header, the colour masks and the palette.
///
/// A 40-byte info header has no room for bit masks, so `BI_BITFIELDS` puts them right after
/// it; the later headers carry them inside themselves, and only a paletted bitmap has a
/// palette at all.
fn dib_pixels(dib: &[u8]) -> Option<usize> {
    let header = field(dib, 0)? as usize;
    if header < 12 {
        return None;
    }
    // The core header states its bit count 16 bits in and has no compression or palette size.
    if header == 12 {
        let bits = u16::from_le_bytes([*dib.get(10)?, *dib.get(11)?]) as usize;
        let palette = if bits <= 8 { 1 << bits } else { 0 };
        return Some(header + palette * 3);
    }
    let bits = u16::from_le_bytes([*dib.get(14)?, *dib.get(15)?]) as usize;
    let compression = field(dib, 16)?;
    let used = field(dib, 32)? as usize;
    let palette = if bits <= 8 {
        if used == 0 { 1 << bits } else { used }
    } else {
        0
    };
    let masks = if compression == 3 && header == 40 {
        12
    } else {
        0
    };
    Some(header + masks + palette * 4)
}

/// A little-endian 32-bit field, the only width a bitmap header's numbers use.
fn field(bytes: &[u8], offset: usize) -> Option<u32> {
    let bytes = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// The clipboard's bytes for one format, copied while the clipboard is open.
///
/// `None` when the format is not there, or when the block cannot be locked or sized.
fn block(format: u32) -> Option<Vec<u8>> {
    unsafe {
        let handle = GetClipboardData(format).ok()?;
        let memory = windows::Win32::Foundation::HGLOBAL(handle.0);
        let pointer = GlobalLock(memory);
        if pointer.is_null() {
            return None;
        }
        let length = GlobalSize(memory);
        let bytes = std::slice::from_raw_parts(pointer.cast::<u8>(), length).to_vec();
        let _ = GlobalUnlock(memory);
        Some(bytes)
    }
}

/// The formats one payload is published under.
fn formats(content: &ClipboardContent) -> Option<Vec<(u32, Vec<u8>)>> {
    match content {
        ClipboardContent::Text(text) => Some(vec![(CF_UNICODETEXT.0 as u32, utf16_bytes(text))]),
        ClipboardContent::Bytes { mime, data } => item_formats(mime, data),
        ClipboardContent::Files { paths, effect } => {
            let list = ui_platform::uri_list::encode(paths);
            let mut formats = uri_formats(&list)?;
            let effect = match effect {
                ui_core::DropEffect::Move => 0x2u32,
                ui_core::DropEffect::Copy | ui_core::DropEffect::Link => 0x1u32,
            };
            if let Some(format) = registered("Preferred DropEffect") {
                formats.push((format, effect.to_le_bytes().to_vec()));
            }
            Some(formats)
        }
    }
}

/// The Windows formats one MIME payload becomes, for the clipboard and for a drag.
pub(crate) fn item_formats(mime: &str, data: &[u8]) -> Option<Vec<(u32, Vec<u8>)>> {
    match mime {
        "image/png" => png_formats(data),
        "text/html" => html_formats(data),
        "text/uri-list" => uri_formats(data),
        // A typed string is offered as `CF_UNICODETEXT`, the format every text target reads.
        "text/plain" => Some(vec![(
            CF_UNICODETEXT.0 as u32,
            utf16_bytes(std::str::from_utf8(data).ok()?),
        )]),
        // No other MIME type has a Windows format this backend can produce.
        _ => None,
    }
}

/// The format a dropped path list travels under.
///
/// A target that moves the files itself signals the source by clearing this format on the
/// source's data object; the source then leaves the originals alone.
pub(crate) fn hdrop_format() -> u32 {
    CF_HDROP.0 as u32
}

/// The format a payload's stated drop effect travels under, when the system has one.
///
/// The same format a clipboard's cut marker uses: a drag source writes its preference
/// here, and a target reads it instead of guessing.
pub(crate) fn preferred_effect_format() -> Option<u32> {
    registered("Preferred DropEffect")
}

/// The formats a drop may offer, in the order the engine prefers them.
pub(crate) fn drop_formats() -> Vec<u32> {
    let mut formats = vec![
        CF_HDROP.0 as u32,
        CF_UNICODETEXT.0 as u32,
        CF_TEXT.0 as u32,
        CF_DIBV5.0 as u32,
        CF_DIB.0 as u32,
    ];
    if let Some(png) = registered("PNG") {
        formats.insert(1, png);
    }
    formats
}

/// The MIME type one Windows format carries, when the engine has a name for it.
pub(crate) fn mime_of(format: u32) -> Option<&'static str> {
    if format == CF_HDROP.0 as u32 {
        Some("text/uri-list")
    } else if format == CF_UNICODETEXT.0 as u32 || format == CF_TEXT.0 as u32 {
        Some("text/plain")
    } else if format == CF_DIBV5.0 as u32
        || format == CF_DIB.0 as u32
        || Some(format) == registered("PNG")
    {
        Some("image/png")
    } else {
        None
    }
}

/// The engine's payload for one Windows format, decoded from the block that carries it.
///
/// `None` for a format the engine does not understand, or bytes that do not decode.
pub(crate) fn decode(format: u32, bytes: &[u8]) -> Option<(String, Vec<u8>)> {
    if format == CF_HDROP.0 as u32 {
        return Some(("text/uri-list".to_owned(), uri_bytes(&hdrop_paths(bytes)?)));
    }
    if format == CF_UNICODETEXT.0 as u32 {
        return Some(("text/plain".to_owned(), utf16_text(bytes)?.into_bytes()));
    }
    if format == CF_TEXT.0 as u32 {
        return Some(("text/plain".to_owned(), ansi_text(bytes)?.into_bytes()));
    }
    if Some(format) == registered("PNG") {
        return Some(("image/png".to_owned(), bytes.to_vec()));
    }
    if format == CF_DIBV5.0 as u32 || format == CF_DIB.0 as u32 {
        return Some(("image/png".to_owned(), dib_to_png(bytes).ok()?));
    }
    None
}

/// The paths a `CF_HDROP` block names, read from the block itself.
///
/// The same layout `hdrop` writes: a `DROPFILES` header, then NUL-separated paths.
fn hdrop_paths(bytes: &[u8]) -> Option<Vec<String>> {
    let offset = field(bytes, 0)? as usize;
    let wide = field(bytes, 16)? != 0;
    let rest = bytes.get(offset..)?;
    let mut paths = Vec::new();
    if wide {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let mut start = 0;
        for (index, unit) in units.iter().enumerate() {
            if *unit == 0 {
                // An empty entry after a path is the list's own terminator.
                if index == start {
                    break;
                }
                paths.push(String::from_utf16_lossy(&units[start..index]));
                start = index + 1;
            }
        }
    } else {
        for part in rest.split(|byte| *byte == 0) {
            if part.is_empty() {
                break;
            }
            paths.push(ansi_text(part)?);
        }
    }
    (!paths.is_empty()).then_some(paths)
}

/// A `CF_UNICODETEXT` block as a string; the block may or may not end with a NUL.
fn utf16_text(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// A `CF_TEXT` block decoded in the ANSI code page Windows is running under.
fn ansi_text(bytes: &[u8]) -> Option<String> {
    use windows::Win32::Globalization::{
        CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar,
    };
    let bytes = match bytes.iter().position(|byte| *byte == 0) {
        Some(end) => &bytes[..end],
        None => bytes,
    };
    if bytes.is_empty() {
        return Some(String::new());
    }
    // SAFETY: the source slice is `length` bytes and the destination is sized for the
    // worst case, one UTF-16 unit per byte.
    unsafe {
        let needed = MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None);
        if needed <= 0 {
            return None;
        }
        let mut wide = vec![0u16; needed as usize];
        let written = MultiByteToWideChar(
            CP_ACP,
            MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            bytes,
            Some(&mut wide),
        );
        (written > 0).then(|| String::from_utf16_lossy(&wide[..written as usize]))
    }
}

/// A NUL-terminated UTF-16 string, as `CF_UNICODETEXT` stores it.
fn utf16_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_ne_bytes)
        .collect()
}

/// A PNG is pasted as PNG by browsers and as a DIB by Explorer, Word and Paint; the two DIB
/// headers differ only in what they can say about alpha and colour space.
fn png_formats(data: &[u8]) -> Option<Vec<(u32, Vec<u8>)>> {
    // Bytes that do not decode are not a picture, so they take no DIB with them.
    let image = image::load_from_memory_with_format(data, image::ImageFormat::Png).ok()?;
    let image = image.to_rgba8();
    let width = i32::try_from(image.width()).ok()?;
    let height = i32::try_from(image.height()).ok()?;
    let pixels = bgra_bottom_up(&image);
    Some(vec![
        (registered("PNG")?, data.to_vec()),
        (CF_DIBV5.0 as u32, dib_v5(width, height, &pixels)),
        (CF_DIB.0 as u32, dib(width, height, &pixels)),
    ])
}

/// The pixels in a DIB's order: the bottom row first, each pixel blue, green, red, alpha.
fn bgra_bottom_up(image: &image::RgbaImage) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(image.as_raw().len());
    for row in image.rows().rev() {
        for pixel in row {
            pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    pixels
}

/// `CF_DIBV5`: a `BITMAPV5HEADER`, the pixels, and no file header.
fn dib_v5(width: i32, height: i32, pixels: &[u8]) -> Vec<u8> {
    let header = BITMAPV5HEADER {
        bV5Size: std::mem::size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: width,
        // Positive: a DIB stores its rows bottom-up, which is the order the pixels are in.
        bV5Height: height,
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5SizeImage: pixels.len() as u32,
        bV5RedMask: 0x00ff_0000,
        bV5GreenMask: 0x0000_ff00,
        bV5BlueMask: 0x0000_00ff,
        bV5AlphaMask: 0xff00_0000,
        // LCS_sRGB, the FOURCC 'sRGB', which the bindings do not name.
        bV5CSType: 0x7352_4742,
        ..Default::default()
    };
    let mut block = as_bytes(&header).to_vec();
    block.extend_from_slice(pixels);
    block
}

/// `CF_DIB`: the older `BITMAPINFOHEADER` block, which carries no masks and no colour space.
fn dib(width: i32, height: i32, pixels: &[u8]) -> Vec<u8> {
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width,
        biHeight: height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: pixels.len() as u32,
        ..Default::default()
    };
    let mut block = as_bytes(&header).to_vec();
    block.extend_from_slice(pixels);
    block
}

/// `HTML Format`: the header of byte offsets and the fragment marked inside a document.
fn html_formats(data: &[u8]) -> Option<Vec<(u32, Vec<u8>)>> {
    let fragment = std::str::from_utf8(data).ok()?;
    Some(vec![(registered("HTML Format")?, cf_html(fragment))])
}

/// The block Office and Word read: offsets counted from its first byte, header included.
fn cf_html(fragment: &str) -> Vec<u8> {
    const OPENING: &str = "<html><body>\n<!--StartFragment-->";
    const CLOSING: &str = "<!--EndFragment-->\n</body></html>";
    // The header's length is part of the offsets it carries, so every offset is written ten
    // wide and the length can be measured before any of them is known.
    let start_html = header(0, 0, 0, 0).len();
    let start_fragment = start_html + OPENING.len();
    let end_fragment = start_fragment + fragment.len();
    let end_html = end_fragment + CLOSING.len();
    let mut block = header(start_html, end_html, start_fragment, end_fragment).into_bytes();
    block.extend_from_slice(OPENING.as_bytes());
    block.extend_from_slice(fragment.as_bytes());
    block.extend_from_slice(CLOSING.as_bytes());
    block
}

/// The `CF_HTML` header: four byte offsets, each ten digits so the header's own length is
/// independent of the values it carries.
fn header(
    start_html: usize,
    end_html: usize,
    start_fragment: usize,
    end_fragment: usize,
) -> String {
    format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\n\
         StartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n"
    )
}

/// A uri-list of `file:` URIs as `CF_HDROP`: paths, because the format carries no contents.
fn uri_formats(data: &[u8]) -> Option<Vec<(u32, Vec<u8>)>> {
    let paths = ui_platform::uri_list::decode(data).ok()?;
    if paths.is_empty() {
        return None;
    }
    Some(vec![(CF_HDROP.0 as u32, hdrop(&windows_paths(paths)))])
}

/// The URI list's paths in the shell's spelling: backslashes, and a UNC authority as the
/// two leading backslashes `CF_HDROP` expects.
fn windows_paths(paths: Vec<std::path::PathBuf>) -> Vec<String> {
    paths
        .into_iter()
        .map(|path| {
            let text = path.to_string_lossy().into_owned();
            match text.strip_prefix("//") {
                Some(rest) => format!("\\\\{}", rest.replace('/', "\\")),
                None => text.replace('/', "\\"),
            }
        })
        .collect()
}

/// The shell's paths as the Web's file-list form, through the one URI builder both
/// clipboard directions share.
fn uri_bytes(paths: &[String]) -> Vec<u8> {
    let paths: Vec<std::path::PathBuf> = paths.iter().map(std::path::PathBuf::from).collect();
    ui_platform::uri_list::encode(&paths)
}

/// The `DROPFILES` header and its wide, double-NUL-terminated path list.
fn hdrop(paths: &[String]) -> Vec<u8> {
    let header = DROPFILES {
        pFiles: std::mem::size_of::<DROPFILES>() as u32,
        // Wide, so a path with a character outside the ANSI code page arrives whole.
        fWide: true.into(),
        ..Default::default()
    };
    let mut block = as_bytes(&header).to_vec();
    for path in paths {
        for unit in path.encode_utf16().chain(std::iter::once(0)) {
            block.extend_from_slice(&unit.to_ne_bytes());
        }
    }
    // The list ends with a NUL of its own, after the last path's terminator.
    block.extend_from_slice(&[0, 0]);
    block
}

/// A clipboard format registered by name, such as `"PNG"`; `None` when the shell refuses.
fn registered(name: &str) -> Option<u32> {
    let name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let format = unsafe { RegisterClipboardFormatW(PCWSTR::from_raw(name.as_ptr())) };
    (format != 0).then_some(format)
}

/// Hand `bytes` to the clipboard as `format`; the clipboard owns the block on success.
unsafe fn store(format: u32, bytes: &[u8]) -> bool {
    unsafe {
        let Ok(handle) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else {
            return false;
        };
        let target = GlobalLock(handle);
        if target.is_null() {
            let _ = GlobalFree(Some(handle));
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(handle);
        match SetClipboardData(format, Some(HANDLE(handle.0))) {
            // On success the clipboard owns the block and frees it itself.
            Ok(_) => true,
            Err(_) => {
                let _ = GlobalFree(Some(handle));
                false
            }
        }
    }
}

/// The clipboard's `CF_UNICODETEXT`, read while the clipboard is open.
unsafe fn clipboard_text() -> Option<String> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_err() {
            return None;
        }
        let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
        let block = windows::Win32::Foundation::HGLOBAL(handle.0);
        let pointer = GlobalLock(block);
        if pointer.is_null() {
            return None;
        }
        let text = pointer.cast::<u16>();
        // Bounded by the block the clipboard handed over: nothing guarantees a terminator
        // inside it, and scanning past the end is the bug this bound exists to prevent.
        let capacity = GlobalSize(block) / 2;
        let mut length = 0usize;
        while length < capacity && *text.add(length) != 0 {
            length += 1;
        }
        let slice = std::slice::from_raw_parts(text, length);
        let text = String::from_utf16_lossy(slice);
        let _ = GlobalUnlock(block);
        Some(text)
    }
}

/// The bytes a `repr(C)` header struct begins a DIB with.
fn as_bytes<T>(value: &T) -> &[u8] {
    // SAFETY: the DIB headers are plain `repr(C)` integers, so every byte of one is
    // initialised and reading it as a byte slice cannot observe another type's padding.
    unsafe {
        std::slice::from_raw_parts((value as *const T).cast::<u8>(), std::mem::size_of::<T>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x2 fixture: red and green over blue and white, and one pixel that only `CF_DIBV5`
    /// can carry the alpha of.
    fn picture() -> image::RgbaImage {
        let mut picture = image::RgbaImage::new(2, 2);
        picture.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        picture.put_pixel(1, 0, image::Rgba([0, 255, 0, 255]));
        picture.put_pixel(0, 1, image::Rgba([0, 0, 255, 255]));
        picture.put_pixel(1, 1, image::Rgba([255, 255, 255, 128]));
        picture
    }

    fn png_of(picture: &image::RgbaImage) -> Vec<u8> {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                picture.as_raw(),
                picture.width(),
                picture.height(),
                image::ExtendedColorType::Rgba8,
            )
            .expect("the fixture encodes");
        png
    }

    fn decoded(png: &[u8]) -> image::RgbaImage {
        image::load_from_memory_with_format(png, image::ImageFormat::Png)
            .expect("the read side encodes a PNG")
            .to_rgba8()
    }

    /// A picture copied to a DIB is read back from one, because the clipboard's picture is
    /// whichever format the application chose to write. Row order, channel order and the
    /// alpha a `CF_DIB` cannot carry are what this pins.
    #[test]
    fn a_written_dib_reads_back_as_the_same_picture() {
        let picture = picture();
        let formats = png_formats(&png_of(&picture)).expect("a PNG is a picture");
        let dib = |wanted: u32| {
            formats
                .iter()
                .find(|(format, _)| *format == wanted)
                .map(|(_, bytes)| bytes)
                .expect("the write side offers both DIB headers")
        };

        assert_eq!(
            decoded(&dib_to_png(dib(CF_DIBV5.0 as u32)).expect("the V5 DIB decodes")),
            picture
        );

        // `CF_DIB`'s words have no alpha channel at all, so an application reading one sees
        // the picture, not a hole where the alpha byte was left at zero.
        let mut opaque = picture.clone();
        for pixel in opaque.pixels_mut() {
            pixel[3] = 255;
        }
        assert_eq!(
            decoded(&dib_to_png(dib(CF_DIB.0 as u32)).expect("the DIB decodes")),
            opaque
        );
    }

    /// A file list written for the clipboard is the same block a drop delivers, so the
    /// reader that turns a dropped `CF_HDROP` into MIME must read what the writer produced.
    #[test]
    fn a_file_list_reads_back_through_the_drop_decoder() {
        let block = hdrop(&[
            r"C:\one.png".to_owned(),
            r"\\build\share\two.png".to_owned(),
        ]);
        let (mime, bytes) = decode(CF_HDROP.0 as u32, &block).expect("the block decodes");
        assert_eq!(mime, "text/uri-list");
        assert_eq!(
            String::from_utf8(bytes).expect("a URI list is text"),
            "file:///C:/one.png\r\nfile://build/share/two.png\r\n"
        );
    }

    /// The URI list's paths reach a drop target in the shell's spelling, where a remote
    /// share is the UNC prefix the format expects.
    #[test]
    fn uri_list_paths_become_shell_paths() {
        let paths =
            ui_platform::uri_list::decode(b"file:///C:/one.png\r\nfile://build/share/two.png\r\n")
                .expect("the list decodes");
        assert_eq!(
            windows_paths(paths),
            [
                r"C:\one.png".to_owned(),
                r"\\build\share\two.png".to_owned()
            ]
        );
    }
}
