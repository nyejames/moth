//! User prompt abstraction for scaffold interactivity.
//!
//! WHAT: Hides stdin/stdout behind a trait so tests can script responses.
//! WHY: Scaffold logic needs to ask questions; tests must not block on real stdin.

use std::io;

/// Abstraction over interactive user prompts.
pub trait Prompt {
    /// Ask an open-ended question and return the user's raw input.
    fn ask(&mut self, message: &str) -> Result<String, String>;

    /// Ask a yes/no question. Returns `default` when the user presses Enter.
    fn confirm(&mut self, message: &str, default: bool) -> Result<bool, String>;
}

/// Prompt implementation backed by the real terminal.
pub struct TerminalPrompt;

impl TerminalPrompt {
    pub fn new() -> Self {
        Self
    }
}

const EOF_ERROR: &str = "Input ended before a response was received.";

/// Write `message` to `writer`, flush it, and read one line from `reader`.
///
/// End of input (`read_line` returning 0 bytes) is reported as an error rather
/// than an empty string so callers never confuse closed stdin with pressing Enter.
pub(super) fn read_prompt_line(
    reader: &mut impl io::BufRead,
    writer: &mut impl io::Write,
    message: &str,
) -> Result<String, String> {
    write!(writer, "{message}").map_err(|e| format!("Failed to write prompt to stdout: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("Failed to flush prompt to stdout: {e}"))?;

    let mut input = String::new();
    let bytes_read = reader
        .read_line(&mut input)
        .map_err(|e| format!("Failed to read input from stdin: {e}"))?;
    if bytes_read == 0 {
        return Err(EOF_ERROR.to_string());
    }

    Ok(input
        .trim_end_matches('\n')
        .trim_end_matches('\r')
        .to_owned())
}

impl Prompt for TerminalPrompt {
    fn ask(&mut self, message: &str) -> Result<String, String> {
        read_prompt_line(&mut io::stdin().lock(), &mut io::stdout(), message)
    }

    fn confirm(&mut self, message: &str, default: bool) -> Result<bool, String> {
        let input = self.ask(message)?;

        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Ok(default);
        }

        let normalized = trimmed.to_ascii_lowercase();
        Ok(matches!(normalized.as_str(), "y" | "yes"))
    }
}
