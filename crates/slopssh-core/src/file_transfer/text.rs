//! Decoding for the editor that can be reversed byte for byte: encoding, byte
//! order mark and line endings survive a round trip.

use serde::{Deserialize, Serialize};

use super::error::{ErrorKind, TransferError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoding {
    #[serde(rename = "utf-8")]
    Utf8,
    #[serde(rename = "utf-8-bom")]
    Utf8Bom,
    #[serde(rename = "utf-16le")]
    Utf16Le,
    #[serde(rename = "utf-16be")]
    Utf16Be,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
    Mixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Format {
    pub encoding: Encoding,
    pub line_ending: LineEnding,
}

fn unsupported(reason: &str) -> TransferError {
    TransferError::new(ErrorKind::Unsupported, reason)
}

fn decode_text(bytes: &[u8]) -> Result<(String, Encoding), TransferError> {
    let undecodable = || unsupported("The file is not valid UTF-8 or UTF-16 text");
    let utf16 = |data: &[u8], read: fn([u8; 2]) -> u16| {
        let (pairs, rest) = data.as_chunks::<2>();
        if !rest.is_empty() {
            return Err(undecodable());
        }
        char::decode_utf16(pairs.iter().map(|pair| read(*pair)))
            .collect::<Result<String, _>>()
            .map_err(|_| undecodable())
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return Ok((utf16(rest, u16::from_le_bytes)?, Encoding::Utf16Le));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return Ok((utf16(rest, u16::from_be_bytes)?, Encoding::Utf16Be));
    }
    let (rest, encoding) = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(rest) => (rest, Encoding::Utf8Bom),
        None => (bytes, Encoding::Utf8),
    };
    let text = std::str::from_utf8(rest).map_err(|_| undecodable())?;
    Ok((text.to_string(), encoding))
}

/// Splits into line contents and their terminators; the last line has none.
fn lines(text: &str) -> Vec<(&str, &str)> {
    let mut result = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['\r', '\n']) {
        let length = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
        result.push((&rest[..at], &rest[at..at + length]));
        rest = &rest[at + length..];
    }
    result.push((rest, ""));
    result
}

fn line_ending(text: &str) -> LineEnding {
    let mut found = None;
    for (_, ending) in lines(text) {
        let ending = match ending {
            "\r\n" => LineEnding::CrLf,
            "\n" => LineEnding::Lf,
            "\r" => LineEnding::Cr,
            _ => continue,
        };
        if found.is_some_and(|found| found != ending) {
            return LineEnding::Mixed;
        }
        found = Some(ending);
    }
    found.unwrap_or(LineEnding::Lf)
}

/// Returns text with `\n` line breaks, which is what a text area holds.
pub fn decode(bytes: &[u8]) -> Result<(String, Format), TransferError> {
    let (text, encoding) = decode_text(bytes)?;
    let binary =
        |c: char| matches!(c, '\0'..='\u{8}' | '\u{b}' | '\u{e}'..='\u{1a}' | '\u{1c}'..='\u{1f}');
    if text.contains(binary) {
        return Err(unsupported("The file looks binary"));
    }
    let format = Format {
        encoding,
        line_ending: line_ending(&text),
    };
    Ok((text.replace("\r\n", "\n").replace('\r', "\n"), format))
}

/// For each new line, the index of the unchanged original line, if any.
fn align(old: &[(&str, &str)], new: &[&str]) -> Vec<Option<usize>> {
    let mut matched = vec![None; new.len()];
    let prefix = old
        .iter()
        .zip(new)
        .take_while(|(old, new)| old.0 == **new)
        .count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(old, new)| old.0 == **new)
        .count();
    for (index, slot) in matched.iter_mut().enumerate().take(prefix) {
        *slot = Some(index);
    }
    for back in 0..suffix {
        matched[new.len() - 1 - back] = Some(old.len() - 1 - back);
    }
    let (a, b) = (
        &old[prefix..old.len() - suffix],
        &new[prefix..new.len() - suffix],
    );
    // Longest common subsequence of the edited region, within a bounded table.
    if a.is_empty() || b.is_empty() || a.len().saturating_mul(b.len()) > 4_000_000 {
        return matched;
    }
    let width = b.len() + 1;
    let mut table = vec![0u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i * width + j] = if a[i].0 == b[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].0 == b[j] {
            matched[prefix + j] = Some(prefix + i);
            i += 1;
            j += 1;
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    matched
}

/// Reverses [`decode`]. With mixed endings, unchanged lines keep the ending
/// they have in `original`; new lines get the most common one.
pub fn encode(text: &str, format: Format, original: Option<&[u8]>) -> Vec<u8> {
    let normalised = text.replace("\r\n", "\n").replace('\r', "\n");
    let joined = match format.line_ending {
        LineEnding::Lf => normalised,
        LineEnding::CrLf => normalised.replace('\n', "\r\n"),
        LineEnding::Cr => normalised.replace('\n', "\r"),
        LineEnding::Mixed => {
            let old_text = original
                .and_then(|bytes| decode_text(bytes).ok())
                .map_or_else(String::new, |(text, _)| text);
            let old = lines(&old_text);
            let count = |wanted: &str| old.iter().filter(|line| line.1 == wanted).count();
            let dominant = if count("\r\n") > count("\n") {
                "\r\n"
            } else {
                "\n"
            };
            let new: Vec<&str> = normalised.split('\n').collect();
            let matched = align(&old, &new);
            let mut joined = String::with_capacity(normalised.len());
            for (index, line) in new.iter().enumerate() {
                joined.push_str(line);
                if index + 1 < new.len() {
                    let kept = matched[index]
                        .map(|at| old[at].1)
                        .filter(|ending| !ending.is_empty());
                    joined.push_str(kept.unwrap_or(dominant));
                }
            }
            joined
        }
    };
    match format.encoding {
        Encoding::Utf8 => joined.into_bytes(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF], joined.as_bytes()].concat(),
        Encoding::Utf16Le => [0xFF, 0xFE]
            .into_iter()
            .chain(joined.encode_utf16().flat_map(u16::to_le_bytes))
            .collect(),
        Encoding::Utf16Be => [0xFE, 0xFF]
            .into_iter()
            .chain(joined.encode_utf16().flat_map(u16::to_be_bytes))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(bytes: &[u8]) {
        let (text, format) = decode(bytes).unwrap();
        assert!(!text.contains('\r'));
        assert_eq!(encode(&text, format, Some(bytes)), bytes, "{format:?}");
    }

    #[test]
    fn preserves_encoding_bom_and_line_endings() {
        round_trip(b"");
        round_trip(b"a\nb\n");
        round_trip(b"a\r\nb\r\n");
        round_trip(b"a\rb");
        round_trip(b"a\r\nb\nc\rd");
        round_trip("\u{feff}héllo ü\r\n".as_bytes());
        round_trip(&[
            0xFF, 0xFE, b'a', 0, b'\r', 0, b'\n', 0, 0x3D, 0xD8, 0x00, 0xDE,
        ]);
        round_trip(&[0xFE, 0xFF, 0, b'a', 0, b'\n']);
    }

    #[test]
    fn edits_keep_the_file_format() {
        let original = b"\xEF\xBB\xBFone\r\ntwo\r\n";
        let (_, format) = decode(original).unwrap();
        assert_eq!(
            encode("one\ntwo\nthree\n", format, Some(original)),
            b"\xEF\xBB\xBFone\r\ntwo\r\nthree\r\n"
        );
    }

    #[test]
    fn mixed_endings_stay_on_their_own_lines() {
        let original = b"a\r\nb\nc\r\nd\ne\r\n";
        let (_, format) = decode(original).unwrap();
        assert_eq!(format.line_ending, LineEnding::Mixed);
        // Two separate edits; the lines between and around them keep theirs.
        assert_eq!(
            encode("a\nB\nc\nd\nE\n", format, Some(original)),
            b"a\r\nB\r\nc\r\nd\nE\r\n"
        );
    }

    #[test]
    fn rejects_binary_and_undecodable_files() {
        for bytes in [
            &b"a\0b"[..],
            b"\x7fELF\x02\x01\x01",
            b"\xff\xfe\x00\x00a\x00\x00\x00",
            b"caf\xe9",
            b"\xff\xfeodd",
            b"\xff\xfe\x00\xd8",
        ] {
            let error = decode(bytes).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unsupported, "{bytes:?}");
        }
    }
}
