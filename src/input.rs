//! Input acquisition. Only explicitly selected sources are read: inline
//! text, standard input, and files named with `--file`. Directories are
//! never traversed.

use std::io::Read;
use std::path::Path;

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::optimizer::ContextDoc;

/// Maximum size of the primary input and of each context file.
pub const MAX_INPUT_BYTES: u64 = 1024 * 1024;
/// Maximum number of context files.
pub const MAX_CONTEXT_FILES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputFormat {
    Text,
    Json,
}

impl std::str::FromStr for InputFormat {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        match s {
            "text" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            _ => Err(format!("invalid value '{s}'; expected one of: text, json")),
        }
    }
}

/// JSON input document accepted with `--input-format json`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct JsonInput {
    input: String,
    #[serde(default)]
    context: Vec<ContextDoc>,
}

/// Read a bounded amount of UTF-8 text from a reader.
pub fn read_limited(reader: impl Read, what: &str) -> Result<String> {
    let mut buf = Vec::new();
    reader
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| Error::Input(format!("cannot read {what}: {e}")))?;
    if buf.len() as u64 > MAX_INPUT_BYTES {
        return Err(Error::Input(format!("{what} exceeds {MAX_INPUT_BYTES} bytes")));
    }
    String::from_utf8(buf).map_err(|_| Error::Input(format!("{what} is not valid UTF-8 text")))
}

/// Read one explicitly selected context file.
pub fn read_context_file(path: &Path) -> Result<ContextDoc> {
    let content = read_text_file(path)?;
    // Only the file name is sent to the provider, never the full path.
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "context".to_string());
    Ok(ContextDoc { name, content })
}

/// Read an explicitly selected regular file as bounded UTF-8 text.
pub fn read_text_file(path: &Path) -> Result<String> {
    let meta = std::fs::metadata(path).map_err(|e| Error::Input(format!("cannot access {}: {e}", path.display())))?;
    if !meta.is_file() {
        return Err(Error::Input(format!("{} is not a regular file", path.display())));
    }
    if meta.len() > MAX_INPUT_BYTES {
        return Err(Error::Input(format!("{} exceeds {MAX_INPUT_BYTES} bytes", path.display())));
    }
    let file = std::fs::File::open(path).map_err(|e| Error::Input(format!("cannot open {}: {e}", path.display())))?;
    read_limited(file, &path.display().to_string())
}

/// Resolve the primary input and any context embedded in JSON input.
///
/// Convention: `--input TEXT` supplies text inline; `--input -` or an
/// omitted `--input` with piped stdin reads standard input. When stdin is
/// a terminal and no input is given, an error is returned instead of
/// prompting interactively.
pub fn resolve_input(
    inline: Option<&str>,
    format: InputFormat,
    stdin_is_terminal: bool,
    read_stdin: impl FnOnce() -> Result<String>,
) -> Result<(String, Vec<ContextDoc>)> {
    let raw = match inline {
        Some("-") => read_stdin()?,
        Some(text) => {
            if text.len() as u64 > MAX_INPUT_BYTES {
                return Err(Error::Input(format!("--input exceeds {MAX_INPUT_BYTES} bytes")));
            }
            text.to_string()
        }
        None if stdin_is_terminal => {
            return Err(Error::Input("no input provided; use --input TEXT, --input -, or pipe text via stdin".into()))
        }
        None => read_stdin()?,
    };
    let (input, context) = match format {
        InputFormat::Text => (raw, Vec::new()),
        InputFormat::Json => {
            let doc: JsonInput =
                serde_json::from_str(&raw).map_err(|e| Error::Input(format!("invalid JSON input: {e}")))?;
            (doc.input, doc.context)
        }
    };
    if input.trim().is_empty() {
        return Err(Error::Input("input is empty".into()));
    }
    Ok((input, context))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_stdin() -> Result<String> {
        panic!("stdin must not be read")
    }

    #[test]
    fn inline_text_wins_and_dash_reads_stdin() {
        let (i, c) = resolve_input(Some("hello"), InputFormat::Text, true, no_stdin).unwrap();
        assert_eq!(i, "hello");
        assert!(c.is_empty());
        let (i, _) = resolve_input(Some("-"), InputFormat::Text, true, || Ok("piped".into())).unwrap();
        assert_eq!(i, "piped");
        let (i, _) = resolve_input(None, InputFormat::Text, false, || Ok("piped".into())).unwrap();
        assert_eq!(i, "piped");
    }

    #[test]
    fn terminal_without_input_errors_instead_of_prompting() {
        assert!(matches!(resolve_input(None, InputFormat::Text, true, no_stdin), Err(Error::Input(_))));
    }

    #[test]
    fn empty_input_is_rejected() {
        assert!(resolve_input(Some("  \n"), InputFormat::Text, true, no_stdin).is_err());
    }

    #[test]
    fn json_input_with_context() {
        let json = r#"{"input":"Do X","context":[{"name":"n.md","content":"c"}]}"#;
        let (i, c) = resolve_input(Some(json), InputFormat::Json, true, no_stdin).unwrap();
        assert_eq!(i, "Do X");
        assert_eq!(c[0].name, "n.md");
        assert!(resolve_input(Some(r#"{"input":"x","extra":1}"#), InputFormat::Json, true, no_stdin).is_err());
        assert!(resolve_input(Some("not json"), InputFormat::Json, true, no_stdin).is_err());
    }

    #[test]
    fn limited_reader_rejects_oversized_and_non_utf8() {
        let big = vec![b'a'; (MAX_INPUT_BYTES + 1) as usize];
        assert!(read_limited(&big[..], "stdin").is_err());
        assert!(read_limited(&[0xff, 0xfe][..], "stdin").is_err());
    }

    #[test]
    fn context_file_rules() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_context_file(dir.path()).is_err(), "directories must be rejected");
        let p = dir.path().join("notes.md");
        std::fs::write(&p, "synthetic notes").unwrap();
        let d = read_context_file(&p).unwrap();
        assert_eq!(d.name, "notes.md");
        assert_eq!(d.content, "synthetic notes");
        assert!(read_context_file(&dir.path().join("missing.md")).is_err());
    }
}
