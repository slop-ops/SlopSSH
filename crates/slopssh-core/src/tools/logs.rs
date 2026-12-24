//! Bounded, offset-addressed reading and searching of remote text files.

use std::future::Future;

use serde::{Deserialize, Serialize};

use super::remote_exec::{CommandResult, ExecEnd, ExecLimits};
use super::{ToolError, path_arg, run_tool, sh_command};
use crate::ssh::connection::ClientHandler;

/// Bytes of file content requested for one page.
pub const PAGE_BYTES: u64 = 128 * 1024;
/// Lines returned by one page.
pub const PAGE_LINES: usize = 1000;
/// Bytes of one line kept for display.
pub const LINE_BYTES: usize = 4096;
/// Matches returned by one search request.
pub const SEARCH_MATCHES: usize = 200;
/// Bytes of a matching line transferred, including its offset prefix.
const MATCH_BYTES: usize = 600;
/// Upper bound on the header that precedes page content.
const HEADER_BYTES: usize = 256;

/// Exits with a distinct status for each reason the file cannot be read.
const CHECK_FILE: &str = r#"f=$1
if ! meta=$(LC_ALL=C stat -Lc '%d %i %s' -- "$f" 2>&1); then
  case $meta in *'ermission denied'*) exit 77;; *) exit 66;; esac
fi
[ -f "$f" ] || exit 65
[ -r "$f" ] || exit 77
set -- "$2" "$3" "$4" $meta
"#;

// After CHECK_FILE: $1 mode, $2 offset, $3 length, $4 device, $5 inode, $6 size.
const PAGE: &str = r#"size=$6
case $1 in
  tail) end=$size; start=$((end - $3));;
  before) end=$(($2 < size ? $2 : size)); start=$((end - $3));;
  after) start=$(($2 < size ? $2 : size)); end=$((start + $3));;
  around) start=$(($2 - $3 / 4)); end=$((start < 0 ? $3 : start + $3));;
esac
[ "$start" -lt 0 ] && start=0
[ "$start" -gt "$size" ] && start=$size
[ "$end" -gt "$size" ] && end=$size
from=$((start > 0 ? start - 1 : 0))
echo "$4 $5 $size $from $start"
tail -c +$((from + 1)) -- "$f" | head -c $((end - from))"#;

// After CHECK_FILE: $1 pattern, $2 offset, $3 match limit.
const SEARCH: &str = r#"echo "$6"
tail -c +$(($2 + 1)) -- "$f" | grep -a -b -i -F -m "$3" -e "$1" | cut -b 1-600"#;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PageMode {
    /// The last page of the file.
    Tail,
    /// The page ending at the offset.
    Before,
    /// The page starting at the offset.
    After,
    /// A page containing the line that starts at the offset.
    Around,
}

impl PageMode {
    fn name(self) -> &'static str {
        match self {
            Self::Tail => "tail",
            Self::Before => "before",
            Self::After => "after",
            Self::Around => "around",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LogLine {
    /// Byte offset of the first byte of this line or fragment.
    pub offset: u64,
    pub text: String,
    /// The line is longer than the displayed text.
    pub truncated: bool,
    /// The fragment starts in the middle of a line.
    pub continued: bool,
    /// The file ends without a newline after this line.
    pub partial: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogPage {
    /// Device and inode identify the file across rotations.
    pub device: String,
    pub inode: String,
    pub size: u64,
    pub start: u64,
    /// Where the next forward read starts. An unterminated last line is read again.
    pub end: u64,
    pub lines: Vec<LogLine>,
    /// Bytes received from the server for this page.
    pub transferred: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogMatch {
    pub offset: u64,
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogMatches {
    pub size: u64,
    pub matches: Vec<LogMatch>,
    /// Pass back as `from` to continue after the last returned match.
    pub next_offset: Option<u64>,
    pub timed_out: bool,
    pub transferred: u64,
}

fn file_error(result: &CommandResult) -> ToolError {
    match result.exit_code {
        65 => ToolError::NotAFile,
        66 => ToolError::NotFound,
        77 => ToolError::PermissionDenied,
        _ => ToolError::Failed(result.stderr_string().trim().to_string()),
    }
}

fn bad_output() -> ToolError {
    ToolError::Failed("Unexpected output while reading the file".into())
}

/// Cuts `bytes` for display and reports whether anything was dropped.
fn display(bytes: &[u8]) -> (String, bool) {
    let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    let mut length = bytes.len().min(LINE_BYTES);
    let truncated = length < bytes.len();
    if truncated {
        // Do not split a UTF-8 sequence.
        while length > LINE_BYTES - 4 && bytes[length] & 0xC0 == 0x80 {
            length -= 1;
        }
    }
    (
        String::from_utf8_lossy(&bytes[..length]).into_owned(),
        truncated,
    )
}

fn parse_page(output: &[u8], mode: PageMode, offset: u64) -> Result<LogPage, ToolError> {
    let header_end = output
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or_else(bad_output)?;
    let header = String::from_utf8_lossy(&output[..header_end]);
    let fields: Vec<&str> = header.split(' ').collect();
    let [device, inode, size, from, start] = fields[..] else {
        return Err(bad_output());
    };
    let number = |value: &str| value.parse::<u64>().map_err(|_| bad_output());
    let (size, from, mut start) = (number(size)?, number(from)?, number(start)?);
    let data = &output[header_end + 1..];
    let skip = (start - from.min(start)) as usize;
    let mut body = data.get(skip..).unwrap_or_default();
    let mut boundary = start == 0 || data.first() == Some(&b'\n');

    if !boundary && mode != PageMode::After {
        let newline = body.iter().position(|byte| *byte == b'\n');
        let to_offset = offset.saturating_sub(start) as usize;
        let drop = match newline {
            // Keep the requested line when dropping the partial one.
            Some(index) if mode == PageMode::Around && index < to_offset => Some(index + 1),
            _ if mode == PageMode::Around => Some(to_offset.min(body.len())),
            Some(index) if index + 1 < body.len() => Some(index + 1),
            _ => None,
        };
        if let Some(count) = drop {
            body = &body[count..];
            start += count as u64;
            boundary = true;
        }
    }

    let at_eof = start + body.len() as u64 >= size;
    if !at_eof
        && !body.ends_with(b"\n")
        && let Some(index) = body.iter().rposition(|byte| *byte == b'\n')
    {
        body = &body[..=index];
    }

    let mut lines = Vec::new();
    let mut position = start;
    for raw in body.split_inclusive(|byte| *byte == b'\n') {
        let content = raw.strip_suffix(b"\n").unwrap_or(raw);
        let (text, truncated) = display(content);
        lines.push(LogLine {
            offset: position,
            text,
            truncated,
            continued: lines.is_empty() && !boundary,
            partial: at_eof && content.len() == raw.len(),
        });
        position += raw.len() as u64;
    }
    let mut end = position;

    if lines.len() > PAGE_LINES {
        let excess = lines.len() - PAGE_LINES;
        let first = match mode {
            PageMode::Tail | PageMode::Before => excess,
            PageMode::After => 0,
            PageMode::Around => lines
                .partition_point(|line| line.offset < offset)
                .saturating_sub(PAGE_LINES / 4)
                .min(excess),
        };
        if first + PAGE_LINES < lines.len() {
            end = lines[first + PAGE_LINES].offset;
        }
        lines.truncate(first + PAGE_LINES);
        lines.drain(..first);
        start = lines[0].offset;
    }
    if let Some(last) = lines.last()
        && last.partial
    {
        end = last.offset;
    }

    Ok(LogPage {
        device: device.to_string(),
        inode: inode.to_string(),
        size,
        start,
        end,
        lines,
        transferred: output.len() as u64,
    })
}

/// Reads one page of `path`. At most `PAGE_BYTES` of the file are transferred.
pub async fn read_page(
    handle: &russh::client::Handle<ClientHandler>,
    path: &str,
    mode: PageMode,
    offset: u64,
    cancel: impl Future<Output = ()>,
) -> Result<LogPage, ToolError> {
    let path = path_arg(path)?;
    let command = sh_command(
        &format!("{CHECK_FILE}{PAGE}"),
        &[
            &path,
            mode.name(),
            &offset.to_string(),
            &PAGE_BYTES.to_string(),
        ],
    );
    let limits = ExecLimits {
        max_stdout: PAGE_BYTES as usize + HEADER_BYTES,
        ..ExecLimits::timeout_secs(30)
    };
    let result = run_tool(handle, &command, limits, cancel).await?;
    if result.end == ExecEnd::TimedOut {
        return Err(ToolError::TimedOut);
    }
    if result.exit_code != 0 {
        return Err(file_error(&result));
    }
    parse_page(&result.stdout, mode, offset)
}

fn parse_matches(output: &[u8], from: u64) -> Result<(u64, Vec<LogMatch>), ToolError> {
    let mut lines = output.split_inclusive(|byte| *byte == b'\n');
    let size = lines
        .next()
        .and_then(|line| std::str::from_utf8(line).ok())
        .and_then(|line| line.trim().parse().ok())
        .ok_or_else(bad_output)?;
    let matches = lines
        .filter_map(|line| {
            // A line cut off by a deadline is dropped.
            let line = line.strip_suffix(b"\n")?;
            let colon = line.iter().position(|byte| *byte == b':')?;
            let offset: u64 = std::str::from_utf8(&line[..colon]).ok()?.parse().ok()?;
            let (text, truncated) = display(&line[colon + 1..]);
            Some(LogMatch {
                offset: from + offset,
                text,
                truncated: truncated || line.len() >= MATCH_BYTES,
            })
        })
        .collect();
    Ok((size, matches))
}

/// Searches the whole file on the server for a fixed, case-insensitive string.
/// `from` must be a line start, normally zero or a previous `next_offset`.
pub async fn search(
    handle: &russh::client::Handle<ClientHandler>,
    path: &str,
    query: &str,
    from: u64,
    cancel: impl Future<Output = ()>,
) -> Result<LogMatches, ToolError> {
    let path = path_arg(path)?;
    if query.is_empty() || query.len() > 1024 || query.contains(['\0', '\n']) {
        return Err(ToolError::Invalid(
            "Search text must be a single line of up to 1024 bytes".into(),
        ));
    }
    let command = sh_command(
        &format!("{CHECK_FILE}{SEARCH}"),
        &[
            &path,
            query,
            &from.to_string(),
            &(SEARCH_MATCHES + 1).to_string(),
        ],
    );
    let limits = ExecLimits {
        max_stdout: (SEARCH_MATCHES + 2) * (MATCH_BYTES + 1),
        ..ExecLimits::timeout_secs(120)
    };
    let result = run_tool(handle, &command, limits, cancel).await?;
    let timed_out = result.end == ExecEnd::TimedOut;
    if !timed_out && result.exit_code != 0 {
        return Err(file_error(&result));
    }
    let (size, mut matches) = parse_matches(&result.stdout, from)?;
    let next_offset = matches.get(SEARCH_MATCHES).map(|found| found.offset);
    matches.truncate(SEARCH_MATCHES);
    Ok(LogMatches {
        size,
        matches,
        next_offset,
        timed_out,
        transferred: result.stdout.len() as u64,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;

    /// Runs the page script against a real local file.
    fn page(content: &[u8], mode: PageMode, offset: u64, length: u64) -> LogPage {
        let path = std::env::temp_dir().join(format!("slopssh-page-{}", uuid::Uuid::new_v4()));
        std::fs::File::create(&path)
            .unwrap()
            .write_all(content)
            .unwrap();
        let command = sh_command(
            &format!("{CHECK_FILE}{PAGE}"),
            &[
                path.to_str().unwrap(),
                mode.name(),
                &offset.to_string(),
                &length.to_string(),
            ],
        );
        let output = std::process::Command::new("sh")
            .args(["-c", &command])
            .output()
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(output.status.success(), "{output:?}");
        parse_page(&output.stdout, mode, offset).unwrap()
    }

    fn texts(page: &LogPage) -> Vec<&str> {
        page.lines.iter().map(|line| line.text.as_str()).collect()
    }

    #[test]
    fn tail_drops_the_leading_partial_line() {
        let result = page(b"first\nsecond\nthird\n", PageMode::Tail, 0, 10);
        assert_eq!(texts(&result), ["third"]);
        assert_eq!((result.start, result.end, result.size), (13, 19, 19));
    }

    #[test]
    fn pages_backward_and_forward_without_gaps() {
        let content = b"aaaa\nbbbb\ncccc\ndddd\n";
        let last = page(content, PageMode::Tail, 0, 10);
        assert_eq!(texts(&last), ["cccc", "dddd"]);
        let earlier = page(content, PageMode::Before, last.start, 10);
        assert_eq!(texts(&earlier), ["aaaa", "bbbb"]);
        let again = page(content, PageMode::After, earlier.end, 12);
        assert_eq!(texts(&again), ["cccc", "dddd"]);
        assert_eq!(again.end, 20);
    }

    #[test]
    fn an_unterminated_last_line_is_read_again() {
        let result = page(b"done\nhalf", PageMode::Tail, 0, 100);
        assert_eq!(texts(&result), ["done", "half"]);
        assert!(result.lines[1].partial);
        assert_eq!(result.end, 5);
        let grown = page(b"done\nhalfway\n", PageMode::After, result.end, 100);
        assert_eq!(texts(&grown), ["halfway"]);
    }

    #[test]
    fn a_line_longer_than_the_page_advances_in_marked_fragments() {
        let content = vec![b'x'; 10_000];
        let first = page(&content, PageMode::After, 0, 6000);
        assert!(first.lines[0].truncated);
        assert_eq!(first.lines[0].text.len(), LINE_BYTES);
        assert_eq!(first.end, 6000);
        let second = page(&content, PageMode::After, first.end, 6000);
        assert!(second.lines[0].continued);
    }

    #[test]
    fn around_keeps_the_requested_line() {
        let content = b"zero\none\ntwo\nthree\nfour\n";
        let result = page(content, PageMode::Around, 9, 12);
        assert!(
            result
                .lines
                .iter()
                .any(|line| line.offset == 9 && line.text == "two")
        );
        assert!(result.lines.iter().all(|line| !line.continued));
    }

    #[test]
    fn the_line_cap_keeps_the_newest_lines_of_a_tail() {
        let content = "x\n".repeat(PAGE_LINES + 5);
        let result = page(content.as_bytes(), PageMode::Tail, 0, PAGE_BYTES);
        assert_eq!(result.lines.len(), PAGE_LINES);
        assert_eq!(result.start, 10);
        assert_eq!(result.end, content.len() as u64);
    }

    #[test]
    fn empty_and_shrunken_files_return_no_lines() {
        assert!(page(b"", PageMode::Tail, 0, 100).lines.is_empty());
        let shrunk = page(b"new\n", PageMode::After, 5000, 100);
        assert!(shrunk.lines.is_empty());
        assert_eq!(shrunk.size, 4);
    }

    #[test]
    fn matches_are_offset_and_incomplete_output_is_dropped() {
        let (size, matches) = parse_matches(b"900\n0:alpha\n42:beta\n50:gam", 100).unwrap();
        assert_eq!(size, 900);
        let offsets: Vec<u64> = matches.iter().map(|found| found.offset).collect();
        assert_eq!(offsets, [100, 142]);
    }
}
