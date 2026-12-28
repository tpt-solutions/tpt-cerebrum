//! Minimal DICOM Part 10 metadata reader.
//!
//! Reads only the curated tag set used by [`crate::parse_dicom`]. It supports the
//! little-endian Explicit VR and Implicit VR transfer syntaxes, skips sequences
//! (including undefined-length ones), and stops before Pixel Data, which is never
//! decoded here. Big-endian and deflated files are rejected rather than misread.

use std::collections::HashMap;
use std::path::Path;

const EXPLICIT_LE: &str = "1.2.840.10008.1.2.1";
const IMPLICIT_LE: &str = "1.2.840.10008.1.2";
const EXPLICIT_BE: &str = "1.2.840.10008.1.2.2";
const DEFLATED: &str = "1.2.840.10008.1.2.1.99";

/// How a tag's value is decoded when read by keyword.
#[derive(Clone, Copy)]
enum Kind {
    /// ASCII text (`DS`, `IS`, `CS`, `LO`, `UI`, ...), trimmed of padding.
    Text,
    /// Unsigned 16-bit little-endian integer (`US`), returned as decimal text.
    U16,
}

/// Keyword lookup table for the tags the parser reads.
const KEYWORDS: &[(&str, (u16, u16), Kind)] = &[
    ("TransferSyntaxUID", (0x0002, 0x0010), Kind::Text),
    ("Modality", (0x0008, 0x0060), Kind::Text),
    ("SeriesDescription", (0x0008, 0x103E), Kind::Text),
    ("NumberOfFrames", (0x0028, 0x0008), Kind::Text),
    ("Rows", (0x0028, 0x0010), Kind::U16),
    ("Columns", (0x0028, 0x0011), Kind::U16),
    ("PixelSpacing", (0x0028, 0x0030), Kind::Text),
    ("SliceThickness", (0x0018, 0x0050), Kind::Text),
    ("ImagePositionPatient", (0x0020, 0x0032), Kind::Text),
    ("ImageOrientationPatient", (0x0020, 0x0037), Kind::Text),
];

/// Tag that starts pixel data; nothing after it is read.
const PIXEL_DATA: (u16, u16) = (0x7FE0, 0x0010);
const ITEM: (u16, u16) = (0xFFFE, 0xE000);
const ITEM_DELIMITER: (u16, u16) = (0xFFFE, 0xE00D);
const SEQUENCE_DELIMITER: (u16, u16) = (0xFFFE, 0xE0DD);
const UNDEFINED_LENGTH: u32 = 0xFFFF_FFFF;

/// VRs whose explicit-VR header carries a 2-byte reserved field and a 4-byte length.
const LONG_VRS: &[&[u8; 2]] =
    &[b"OB", b"OD", b"OF", b"OL", b"OU", b"OV", b"OW", b"SQ", b"UC", b"UN", b"UR", b"UT"];

/// Tag values read from one DICOM file, keyed by tag.
#[derive(Debug, Default)]
pub(crate) struct DicomTags {
    values: HashMap<(u16, u16), Vec<u8>>,
}

impl DicomTags {
    /// Read the curated tag set from a DICOM Part 10 file on disk.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        Self::from_bytes(&bytes)
    }

    /// Read the curated tag set from an in-memory DICOM Part 10 file.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 132 || &bytes[128..132] != b"DICM" {
            return Err("missing DICM preamble; not a DICOM Part 10 file".into());
        }

        let mut values = HashMap::new();
        let mut pos = 132;

        // File meta information (group 0002) is always Explicit VR Little Endian.
        while pos + 8 <= bytes.len() && read_tag(bytes, pos)?.0 == 0x0002 {
            let header = header(bytes, pos, false)?;
            let end = element_end(bytes, &header, false)?;
            values.insert(read_tag(bytes, pos)?, bytes[header.value_start..end].to_vec());
            pos = end;
        }

        let implicit = match values.get(&KEYWORDS[0].1).map(|v| transfer_syntax(v)) {
            Some(ts) if ts == IMPLICIT_LE => true,
            Some(ts) if ts == EXPLICIT_LE => false,
            Some(ts) if ts == EXPLICIT_BE || ts == DEFLATED => {
                return Err(format!("unsupported transfer syntax {ts}"));
            }
            // Other transfer syntaxes (e.g. JPEG, RLE) keep metadata in Explicit VR LE.
            Some(_) => false,
            None => return Err("missing TransferSyntaxUID in file meta information".into()),
        };

        while pos + 8 <= bytes.len() {
            let tag = read_tag(bytes, pos)?;
            if tag >= PIXEL_DATA {
                break;
            }
            let header = header(bytes, pos, implicit)?;
            let end = element_end(bytes, &header, implicit)?;
            if wanted(tag) {
                values.insert(tag, bytes[header.value_start..end].to_vec());
            }
            pos = end;
        }

        Ok(Self { values })
    }

    /// Value of the tag with the given keyword, as text. Returns `None` if the tag is
    /// absent or empty.
    pub(crate) fn text(&self, keyword: &str) -> Option<String> {
        let (_, tag, kind) = KEYWORDS.iter().find(|(name, _, _)| *name == keyword)?;
        let raw = self.values.get(tag)?;
        let text = match kind {
            Kind::U16 => {
                if raw.len() < 2 {
                    return None;
                }
                u16::from_le_bytes([raw[0], raw[1]]).to_string()
            }
            Kind::Text => String::from_utf8_lossy(raw)
                .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                .to_string(),
        };
        (!text.is_empty()).then_some(text)
    }
}

fn wanted(tag: (u16, u16)) -> bool {
    KEYWORDS.iter().any(|(_, t, _)| *t == tag)
}

fn transfer_syntax(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string()
}

/// A parsed element header: where its value starts and how long it is.
struct Header {
    value_start: usize,
    /// `None` when the length is undefined (sequences and items).
    length: Option<usize>,
}

fn read_u16(bytes: &[u8], pos: usize) -> Result<u16, String> {
    let b = bytes.get(pos..pos + 2).ok_or_else(|| truncated(pos))?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32(bytes: &[u8], pos: usize) -> Result<u32, String> {
    let b = bytes.get(pos..pos + 4).ok_or_else(|| truncated(pos))?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_tag(bytes: &[u8], pos: usize) -> Result<(u16, u16), String> {
    Ok((read_u16(bytes, pos)?, read_u16(bytes, pos + 2)?))
}

fn truncated(pos: usize) -> String {
    format!("truncated DICOM data at byte {pos}")
}

/// Parse the element header at `pos`. Explicit VR headers are 8 bytes, or 12 for the
/// long-VR forms; implicit VR headers are always 8 bytes.
fn header(bytes: &[u8], pos: usize, implicit: bool) -> Result<Header, String> {
    if implicit {
        let len = read_u32(bytes, pos + 4)?;
        return Ok(Header {
            value_start: pos + 8,
            length: (len != UNDEFINED_LENGTH).then_some(len as usize),
        });
    }

    let vr = bytes.get(pos + 4..pos + 6).ok_or_else(|| truncated(pos))?;
    let is_long = LONG_VRS.iter().any(|long| long[..] == *vr);
    let (value_start, len) = if is_long {
        (pos + 12, read_u32(bytes, pos + 8)?)
    } else {
        (pos + 8, u32::from(read_u16(bytes, pos + 6)?))
    };
    Ok(Header {
        value_start,
        length: (len != UNDEFINED_LENGTH).then_some(len as usize),
    })
}

/// End offset of the element whose header is `header`, skipping sequences as needed.
fn element_end(bytes: &[u8], header: &Header, implicit: bool) -> Result<usize, String> {
    let end = match header.length {
        Some(len) => header.value_start.checked_add(len).ok_or_else(|| truncated(0))?,
        None => skip_sequence(bytes, header.value_start, implicit)?,
    };
    if end > bytes.len() {
        return Err(truncated(end));
    }
    Ok(end)
}

/// Walk the items of an undefined-length sequence starting at `pos` and return the
/// offset just past its sequence delimiter.
fn skip_sequence(bytes: &[u8], mut pos: usize, implicit: bool) -> Result<usize, String> {
    loop {
        let tag = read_tag(bytes, pos)?;
        let len = read_u32(bytes, pos + 4)?;
        pos += 8;

        if tag == SEQUENCE_DELIMITER {
            return Ok(pos);
        }
        if tag != ITEM {
            return Err(format!("unexpected tag {tag:04X?} inside sequence at byte {pos}"));
        }

        if len == UNDEFINED_LENGTH {
            // Undefined-length item: nested elements run until the item delimiter.
            while read_tag(bytes, pos)? != ITEM_DELIMITER {
                let nested = header(bytes, pos, implicit)?;
                pos = element_end(bytes, &nested, implicit)?;
            }
            pos += 8;
        } else {
            pos = pos.checked_add(len as usize).ok_or_else(|| truncated(pos))?;
            if pos > bytes.len() {
                return Err(truncated(pos));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_tag(out: &mut Vec<u8>, group: u16, element: u16) {
        out.extend_from_slice(&group.to_le_bytes());
        out.extend_from_slice(&element.to_le_bytes());
    }

    /// Explicit VR little-endian element with a 2-byte length.
    fn explicit_short(out: &mut Vec<u8>, group: u16, element: u16, vr: &[u8; 2], value: &[u8]) {
        push_tag(out, group, element);
        out.extend_from_slice(vr);
        out.extend_from_slice(&(value.len() as u16).to_le_bytes());
        out.extend_from_slice(value);
    }

    /// Implicit VR little-endian element.
    fn implicit(out: &mut Vec<u8>, group: u16, element: u16, value: &[u8]) {
        push_tag(out, group, element);
        out.extend_from_slice(&(value.len() as u32).to_le_bytes());
        out.extend_from_slice(value);
    }

    fn file_with_transfer_syntax(uid: &str) -> Vec<u8> {
        let mut out = vec![0u8; 128];
        out.extend_from_slice(b"DICM");
        let mut ts = uid.as_bytes().to_vec();
        if ts.len() % 2 == 1 {
            ts.push(b' ');
        }
        explicit_short(&mut out, 0x0002, 0x0010, b"UI", &ts);
        out
    }

    fn sample_dataset(out: &mut Vec<u8>, explicit: bool) {
        let rows = 4u16.to_le_bytes();
        let cols = 3u16.to_le_bytes();
        let put = |out: &mut Vec<u8>, g, e, vr: &[u8; 2], v: &[u8]| {
            if explicit {
                explicit_short(out, g, e, vr, v);
            } else {
                implicit(out, g, e, v);
            }
        };
        put(out, 0x0008, 0x0060, b"CS", b"MR  ");
        put(out, 0x0018, 0x0050, b"DS", b"1.5 ");
        put(out, 0x0020, 0x0032, b"DS", b"-10.0\\20.0\\30.0");
        put(out, 0x0020, 0x0037, b"DS", b"1\\0\\0\\0\\1\\0");
        put(out, 0x0028, 0x0010, b"US", &rows);
        put(out, 0x0028, 0x0011, b"US", &cols);
        put(out, 0x0028, 0x0030, b"DS", b"0.5\\0.5 ");
    }

    #[test]
    fn reads_explicit_little_endian_metadata() {
        let mut bytes = file_with_transfer_syntax(EXPLICIT_LE);
        sample_dataset(&mut bytes, true);
        // Pixel data must stop the scan; trailing bytes are never interpreted.
        push_tag(&mut bytes, 0x7FE0, 0x0010);
        bytes.extend_from_slice(&[0xFF; 16]);

        let tags = DicomTags::from_bytes(&bytes).unwrap();
        assert_eq!(tags.text("Modality").as_deref(), Some("MR"));
        assert_eq!(tags.text("Rows").as_deref(), Some("4"));
        assert_eq!(tags.text("Columns").as_deref(), Some("3"));
        assert_eq!(tags.text("SliceThickness").as_deref(), Some("1.5"));
        assert_eq!(tags.text("PixelSpacing").as_deref(), Some("0.5\\0.5"));
        assert_eq!(tags.text("ImagePositionPatient").as_deref(), Some("-10.0\\20.0\\30.0"));
        assert_eq!(tags.text("SeriesDescription"), None);
    }

    #[test]
    fn reads_implicit_little_endian_metadata() {
        let mut bytes = file_with_transfer_syntax(IMPLICIT_LE);
        sample_dataset(&mut bytes, false);

        let tags = DicomTags::from_bytes(&bytes).unwrap();
        assert_eq!(tags.text("Rows").as_deref(), Some("4"));
        assert_eq!(tags.text("Columns").as_deref(), Some("3"));
        assert_eq!(tags.text("Modality").as_deref(), Some("MR"));
    }

    #[test]
    fn skips_undefined_length_sequences() {
        let mut bytes = file_with_transfer_syntax(EXPLICIT_LE);
        // Sequence (0008,1140) with undefined length holding one undefined-length item.
        push_tag(&mut bytes, 0x0008, 0x1140);
        bytes.extend_from_slice(b"SQ\0\0");
        bytes.extend_from_slice(&UNDEFINED_LENGTH.to_le_bytes());
        push_tag(&mut bytes, 0xFFFE, 0xE000);
        bytes.extend_from_slice(&UNDEFINED_LENGTH.to_le_bytes());
        explicit_short(&mut bytes, 0x0008, 0x1150, b"UI", b"1.2.3 ");
        push_tag(&mut bytes, 0xFFFE, 0xE00D);
        bytes.extend_from_slice(&0u32.to_le_bytes());
        push_tag(&mut bytes, 0xFFFE, 0xE0DD);
        bytes.extend_from_slice(&0u32.to_le_bytes());

        sample_dataset(&mut bytes, true);

        let tags = DicomTags::from_bytes(&bytes).unwrap();
        assert_eq!(tags.text("Modality").as_deref(), Some("MR"));
        assert_eq!(tags.text("Rows").as_deref(), Some("4"));
    }

    #[test]
    fn rejects_big_endian_and_deflated_files() {
        for uid in [EXPLICIT_BE, DEFLATED] {
            let bytes = file_with_transfer_syntax(uid);
            let err = DicomTags::from_bytes(&bytes).unwrap_err();
            assert!(err.contains("unsupported transfer syntax"), "{err}");
        }
    }

    #[test]
    fn rejects_missing_preamble() {
        let err = DicomTags::from_bytes(&[0u8; 200]).unwrap_err();
        assert!(err.contains("DICM"), "{err}");
    }

    #[test]
    fn truncated_element_is_an_error_not_a_panic() {
        let mut bytes = file_with_transfer_syntax(EXPLICIT_LE);
        push_tag(&mut bytes, 0x0028, 0x0010);
        bytes.extend_from_slice(b"US");
        bytes.extend_from_slice(&8u16.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 2]);
        assert!(DicomTags::from_bytes(&bytes).is_err());
    }
}
