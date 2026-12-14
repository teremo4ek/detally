use std::io::{BufRead, Write};

use rustyline::completion::{Completer, FilenameCompleter, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{CompletionType, Config, Context, Editor, Helper, Result};

use crate::common::error::{AppError, AppResult};

pub(crate) trait LineIo {
    fn read_line(&mut self, prompt: &str) -> AppResult<Option<String>>;
    fn read_auth_line(&mut self, prompt: &str) -> AppResult<Option<String>> {
        self.read_line(prompt)
    }
    fn write_line(&mut self, text: &str) -> AppResult<()>;
    fn read_password(&mut self, prompt: &str) -> AppResult<Option<String>> {
        self.read_line(prompt)
    }
    fn add_history(&mut self, _line: &str) {}
}

pub(crate) struct PlainLineIo<'a> {
    input: &'a mut dyn BufRead,
    output: &'a mut dyn Write,
}

impl<'a> PlainLineIo<'a> {
    pub(crate) fn new(input: &'a mut dyn BufRead, output: &'a mut dyn Write) -> Self {
        Self { input, output }
    }
}

impl LineIo for PlainLineIo<'_> {
    fn read_line(&mut self, prompt: &str) -> AppResult<Option<String>> {
        write!(self.output, "{prompt}")
            .and_then(|()| self.output.flush())
            .map_err(|e| AppError::Internal(format!("write failed: {e}")))?;
        let mut buf = String::new();
        match self.input.read_line(&mut buf) {
            Ok(0) => Ok(None),
            Ok(_) => Ok(Some(buf.trim().to_string())),
            Err(e) => Err(AppError::Internal(format!("read failed: {e}"))),
        }
    }

    fn write_line(&mut self, text: &str) -> AppResult<()> {
        writeln!(self.output, "{text}")
            .map_err(|e| AppError::Internal(format!("write failed: {e}")))
    }
}

const COMMANDS: &[&str] = &[
    "upload",
    "stats",
    "items",
    "receipts",
    "unconverted",
    "help",
    "exit",
    "quit",
];
const STATS_WORDS: &[&str] = &[
    "summary",
    "category",
    "account",
    "timeline",
    "day",
    "week",
    "month",
    "year",
    "last",
    "native",
    "from",
    "to",
];
const ITEMS_WORDS: &[&str] = &[
    "day", "week", "month", "year", "last", "top", "find", "from", "to",
];

pub(crate) fn complete_line(line: &str, pos: usize, files: &FilenameCompleter) -> (usize, Vec<Pair>) {
    let before = &line[..pos];
    let word_start = before.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let word = &before[word_start..];
    let verb = before[..word_start].split_whitespace().next();
    let candidates: &[&str] = match verb {
        None => COMMANDS,
        Some("stats") => STATS_WORDS,
        Some("items") => ITEMS_WORDS,
        Some("upload") => {
            return files.complete_path(line, pos).unwrap_or_default();
        }
        _ => return (word_start, Vec::new()),
    };
    let pairs = candidates
        .iter()
        .filter(|c| c.starts_with(word))
        .map(|c| Pair {
            display: (*c).into(),
            replacement: (*c).into(),
        })
        .collect();
    (word_start, pairs)
}

pub(crate) fn hint_line(line: &str, pos: usize) -> Option<String> {
    if line.is_empty() || pos < line.len() || line.contains(char::is_whitespace) {
        return None;
    }
    COMMANDS
        .iter()
        .find(|c| c.len() > line.len() && c.starts_with(line))
        .map(|c| c[line.len()..].to_string())
}

struct CliHelper {
    files: FilenameCompleter,
}

impl CliHelper {
    fn new() -> Self {
        Self {
            files: FilenameCompleter::new(),
        }
    }
}

impl Completer for CliHelper {
    type Candidate = Pair;

    fn complete(&self, line: &str, pos: usize, _ctx: &Context<'_>) -> Result<(usize, Vec<Pair>)> {
        Ok(complete_line(line, pos, &self.files))
    }
}

impl Hinter for CliHelper {
    type Hint = String;

    fn hint(&self, line: &str, pos: usize, _ctx: &Context<'_>) -> Option<String> {
        hint_line(line, pos)
    }
}

impl Highlighter for CliHelper {
    fn highlight_hint<'h>(&self, hint: &'h str) -> std::borrow::Cow<'h, str> {
        std::borrow::Cow::Owned(super::style::dim(hint))
    }
}

impl Validator for CliHelper {}

impl Helper for CliHelper {}

pub(crate) struct EditorLineIo {
    editor: Editor<CliHelper, DefaultHistory>,
    auth_editor: Editor<(), DefaultHistory>,
}

impl EditorLineIo {
    pub(crate) fn new() -> AppResult<Self> {
        let config = Config::builder()
            .completion_type(CompletionType::List)
            .build();
        let mut editor = Editor::with_config(config.clone())
            .map_err(|e| AppError::Internal(format!("terminal init failed: {e}")))?;
        editor.set_helper(Some(CliHelper::new()));
        let auth_editor = Editor::with_config(config)
            .map_err(|e| AppError::Internal(format!("terminal init failed: {e}")))?;
        Ok(Self { editor, auth_editor })
    }
}

fn map_readline(res: rustyline::Result<String>) -> AppResult<Option<String>> {
    match res {
        Ok(line) => Ok(Some(line.trim().to_string())),
        Err(ReadlineError::Interrupted | ReadlineError::Eof) => Ok(None),
        Err(e) => Err(AppError::Internal(format!("read failed: {e}"))),
    }
}

impl LineIo for EditorLineIo {
    fn read_line(&mut self, prompt: &str) -> AppResult<Option<String>> {
        map_readline(self.editor.readline(prompt))
    }

    fn read_auth_line(&mut self, prompt: &str) -> AppResult<Option<String>> {
        map_readline(self.auth_editor.readline(prompt))
    }

    fn read_password(&mut self, prompt: &str) -> AppResult<Option<String>> {
        match rpassword::prompt_password(prompt) {
            Ok(password) => Ok(Some(password.trim().to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
            Err(e) => Err(AppError::Internal(format!("read failed: {e}"))),
        }
    }

    fn write_line(&mut self, text: &str) -> AppResult<()> {
        let mut out = std::io::stdout();
        writeln!(out, "{text}")
            .map_err(|e| AppError::Internal(format!("write failed: {e}")))
    }

    fn add_history(&mut self, line: &str) {
        let _ = self.editor.add_history_entry(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs_text(pairs: &[Pair]) -> Vec<String> {
        pairs.iter().map(|p| p.replacement.clone()).collect()
    }

    #[test]
    fn test_complete_empty_line_lists_all_commands() {
        let files = FilenameCompleter::new();
        let (start, pairs) = complete_line("", 0, &files);
        assert_eq!(start, 0);
        assert_eq!(pairs_text(&pairs), COMMANDS.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    }

    #[test]
    fn test_complete_partial_verb() {
        let files = FilenameCompleter::new();
        let (start, pairs) = complete_line("up", 2, &files);
        assert_eq!(start, 0);
        assert_eq!(pairs_text(&pairs), vec!["upload"]);
    }

    #[test]
    fn test_complete_un_prefix_matches_unconverted() {
        let files = FilenameCompleter::new();
        let (start, pairs) = complete_line("un", 2, &files);
        assert_eq!(start, 0);
        assert_eq!(pairs_text(&pairs), vec!["unconverted"]);
    }

    #[test]
    fn test_complete_stats_words() {
        let files = FilenameCompleter::new();
        let (_, pairs) = complete_line("stats ", 6, &files);
        assert_eq!(pairs_text(&pairs), STATS_WORDS.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    }

    #[test]
    fn test_complete_items_words() {
        let files = FilenameCompleter::new();
        let (start, pairs) = complete_line("items ", 6, &files);
        assert_eq!(start, 6);
        assert_eq!(pairs_text(&pairs), ITEMS_WORDS.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let (_, pairs) = complete_line("items to", 8, &files);
        assert_eq!(pairs_text(&pairs), vec!["top", "to"]);
        let (_, pairs) = complete_line("items fin", 9, &files);
        assert_eq!(pairs_text(&pairs), vec!["find"]);
        let (_, pairs) = complete_line("items da", 8, &files);
        assert_eq!(pairs_text(&pairs), vec!["day"]);
    }

    #[test]
    fn test_complete_stats_last() {
        let files = FilenameCompleter::new();
        let (start, pairs) = complete_line("stats la", 8, &files);
        assert_eq!(start, 6);
        assert_eq!(pairs_text(&pairs), vec!["last"]);
    }

    #[test]
    fn test_complete_stats_partial() {
        let files = FilenameCompleter::new();
        let (start, pairs) = complete_line("stats sum", 9, &files);
        assert_eq!(start, 6);
        assert_eq!(pairs_text(&pairs), vec!["summary"]);
    }

    #[test]
    fn test_complete_stats_timeline_partial() {
        let files = FilenameCompleter::new();
        let (_, pairs) = complete_line("stats tim", 9, &files);
        assert_eq!(pairs_text(&pairs), vec!["timeline"]);
    }

    #[test]
    fn test_complete_stats_native_and_period_words() {
        let files = FilenameCompleter::new();
        let (_, pairs) = complete_line("stats na", 8, &files);
        assert_eq!(pairs_text(&pairs), vec!["native"]);
        let (_, pairs) = complete_line("stats mo", 8, &files);
        assert_eq!(pairs_text(&pairs), vec!["month"]);
        let (_, pairs) = complete_line("stats ye", 8, &files);
        assert_eq!(pairs_text(&pairs), vec!["year"]);
    }

    #[test]
    fn test_complete_stats_from_after_view() {
        let files = FilenameCompleter::new();
        let (_, pairs) = complete_line("stats summary fr", 16, &files);
        assert_eq!(pairs_text(&pairs), vec!["from"]);
    }

    #[test]
    fn test_complete_unknown_verb_no_candidates() {
        let files = FilenameCompleter::new();
        let (_, pairs) = complete_line("foo", 3, &files);
        assert!(pairs.is_empty());
    }

    #[test]
    fn test_complete_after_help_no_candidates() {
        let files = FilenameCompleter::new();
        let (_, pairs) = complete_line("help ", 5, &files);
        assert!(pairs.is_empty());
    }

    #[test]
    fn test_complete_upload_path_delegates_to_filename_completer() {
        let files = FilenameCompleter::new();
        let (start, pairs) = complete_line("upload tests/f", 14, &files);
        assert_eq!(start, 7);
        assert!(!pairs.is_empty());
        assert!(pairs
            .iter()
            .any(|p| p.replacement.contains("tests/fixtures")));
    }

    #[test]
    fn test_hint_extends_partial_command() {
        assert_eq!(hint_line("up", 2), Some("load".to_string()));
        assert_eq!(hint_line("e", 1), Some("xit".to_string()));
        assert_eq!(hint_line("rec", 3), Some("eipts".to_string()));
        assert_eq!(hint_line("s", 1), Some("tats".to_string()));
        assert_eq!(hint_line("unc", 3), Some("onverted".to_string()));
        assert_eq!(hint_line("u", 1), Some("pload".to_string()));
    }

    #[test]
    fn test_hint_none_for_full_command_or_spaces() {
        assert_eq!(hint_line("stats", 5), None);
        assert_eq!(hint_line("", 0), None);
        assert_eq!(hint_line("stats s", 7), None);
        assert_eq!(hint_line("upl", 2), None);
        assert_eq!(hint_line("foo", 3), None);
    }

    #[test]
    fn test_highlight_hint_respects_color_gate() {
        let _guard = crate::cli::style::lock_style();
        let helper = CliHelper::new();
        crate::cli::style::set_for_test(false);
        assert_eq!(helper.highlight_hint("load").as_ref(), "load");
        crate::cli::style::set_for_test(true);
        assert_eq!(helper.highlight_hint("load").as_ref(), "\x1b[90mload\x1b[0m");
        crate::cli::style::set_for_test(false);
    }

    #[test]
    fn test_plain_read_line_writes_prompt_and_trims() {
        let mut input = "  hello  \nsecond\n".as_bytes();
        let mut output = Vec::new();
        let mut io = PlainLineIo::new(&mut input, &mut output);
        assert_eq!(io.read_line("p> ").unwrap(), Some("hello".to_string()));
        assert_eq!(io.read_line("p> ").unwrap(), Some("second".to_string()));
        assert_eq!(io.read_line("p> ").unwrap(), None);
        assert_eq!(String::from_utf8(output).unwrap(), "p> p> p> ");
    }

    #[test]
    fn test_plain_read_password_reads_ordinary_line() {
        let mut input = "password123\n".as_bytes();
        let mut output = Vec::new();
        let mut io = PlainLineIo::new(&mut input, &mut output);
        assert_eq!(
            io.read_password("Password: ").unwrap(),
            Some("password123".to_string())
        );
        assert!(String::from_utf8(output).unwrap().contains("Password: "));
    }

    #[test]
    fn test_plain_read_auth_line_reads_ordinary_line() {
        let mut input = "user@example.com\n".as_bytes();
        let mut output = Vec::new();
        let mut io = PlainLineIo::new(&mut input, &mut output);
        assert_eq!(
            io.read_auth_line("Email: ").unwrap(),
            Some("user@example.com".to_string())
        );
        assert_eq!(io.read_auth_line("x").unwrap(), None);
        assert_eq!(String::from_utf8(output).unwrap(), "Email: x");
    }

    #[test]
    fn test_plain_write_line() {
        let mut input = "".as_bytes();
        let mut output = Vec::new();
        let mut io = PlainLineIo::new(&mut input, &mut output);
        io.write_line("hello").unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "hello\n");
    }
}
