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
const STATS_VIEWS: &[&str] = &["summary", "category", "account", "timeline"];
const UNITS: &[&str] = &["day", "week", "month", "year"];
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
    let word_start = before
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(i, ch)| i + ch.len_utf8());
    let word = &before[word_start..];
    let mut words = before[..word_start].split_whitespace();
    let verb = words.next();
    let typed: Vec<&str> = words.collect();
    let candidates: Vec<&str> = match verb {
        None => COMMANDS.to_vec(),
        Some("stats") => stats_words(&typed),
        Some("items") => items_words(&typed),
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

fn stats_words(typed: &[&str]) -> Vec<&'static str> {
    if asks_a_unit(typed) || typed.last() == Some(&"timeline") {
        return UNITS.to_vec();
    }
    if asks_a_date(typed) {
        return Vec::new();
    }
    let period = has_period(typed);
    let dates = has_dates(typed);
    let view = typed.iter().any(|word| STATS_VIEWS.contains(word));
    STATS_WORDS
        .iter()
        .copied()
        .filter(|word| match *word {
            "summary" | "category" | "account" | "timeline" => !view,
            "native" => !typed.contains(word),
            "day" | "week" | "month" | "year" => !period && !dates,
            "last" => !period && !dates && !typed.contains(word),
            "from" | "to" => !period && !typed.contains(word),
            _ => true,
        })
        .collect()
}

fn items_words(typed: &[&str]) -> Vec<&'static str> {
    if asks_a_unit(typed) {
        return UNITS.to_vec();
    }
    if typed.contains(&"find")
        || asks_a_date(typed)
        || typed.last() == Some(&"top")
    {
        return Vec::new();
    }
    let period = has_period(typed);
    let dates = has_dates(typed);
    ITEMS_WORDS
        .iter()
        .copied()
        .filter(|word| match *word {
            "day" | "week" | "month" | "year" => !period && !dates,
            "last" => !period && !dates && !typed.contains(word),
            "top" => !typed.contains(word),
            "from" | "to" => !period && !typed.contains(word),
            _ => true,
        })
        .collect()
}

fn asks_a_unit(typed: &[&str]) -> bool {
    typed.last() == Some(&"last")
}

fn asks_a_date(typed: &[&str]) -> bool {
    matches!(typed.last(), Some(&"from" | &"to"))
}

fn has_period(typed: &[&str]) -> bool {
    let (mut grouping_next, mut value_next) = (false, false);
    for word in typed {
        let unit = UNITS.contains(word) && !grouping_next;
        let date = word.starts_with(|c: char| c.is_ascii_digit()) && !value_next;
        if unit || date {
            return true;
        }
        grouping_next = *word == "timeline";
        value_next = matches!(*word, "from" | "to" | "top");
    }
    false
}

fn has_dates(typed: &[&str]) -> bool {
    typed.iter().any(|word| matches!(*word, "from" | "to"))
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
    fn test_complete_after_a_multibyte_space() {
        let files = FilenameCompleter::new();
        let (start, pairs) = complete_line("stats\u{00a0}sum", "stats\u{00a0}sum".len(), &files);
        assert_eq!(start, "stats\u{00a0}".len());
        assert_eq!(pairs_text(&pairs), vec!["summary"]);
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

    fn complete_end(line: &str) -> Vec<String> {
        let files = FilenameCompleter::new();
        let (_, pairs) = complete_line(line, line.len(), &files);
        pairs_text(&pairs)
    }

    #[test]
    fn test_complete_stats_after_timeline_offers_the_units() {
        assert_eq!(
            complete_end("stats timeline "),
            ["day", "week", "month", "year"]
        );
        assert_eq!(complete_end("stats timeline we"), ["week"]);
    }

    #[test]
    fn test_complete_stats_does_not_offer_a_typed_view_or_native() {
        assert_eq!(
            complete_end("stats summary "),
            ["day", "week", "month", "year", "last", "native", "from", "to"]
        );
        assert_eq!(
            complete_end("stats native "),
            [
                "summary", "category", "account", "timeline", "day", "week", "month", "year",
                "last", "from", "to"
            ]
        );
    }

    #[test]
    fn test_complete_stats_after_last_offers_the_units() {
        assert_eq!(
            complete_end("stats last "),
            ["day", "week", "month", "year"]
        );
        assert_eq!(
            complete_end("stats last month "),
            ["summary", "category", "account", "timeline", "native"]
        );
    }

    #[test]
    fn test_complete_stats_offers_nothing_after_from_or_to() {
        for line in ["stats from ", "stats to ", "stats summary from "] {
            assert!(complete_end(line).is_empty(), "{line}");
        }
    }

    #[test]
    fn test_complete_stats_after_a_date_offers_no_period() {
        assert_eq!(
            complete_end("stats from 2026-04-01 "),
            ["summary", "category", "account", "timeline", "native", "to"]
        );
        assert_eq!(
            complete_end("stats to 2026-04-30 native "),
            ["summary", "category", "account", "timeline", "from"]
        );
        assert_eq!(
            complete_end("stats 2026-04-22 "),
            ["summary", "category", "account", "timeline", "native"]
        );
    }

    #[test]
    fn test_complete_stats_grouping_is_not_a_period() {
        assert_eq!(
            complete_end("stats timeline week "),
            [
                "day", "week", "month", "year", "last", "native", "from", "to"
            ]
        );
        assert_eq!(
            complete_end("stats timeline month last "),
            ["day", "week", "month", "year"]
        );
        assert_eq!(complete_end("stats timeline day year "), ["native"]);
        assert_eq!(complete_end("stats timeline 2026-04-22 "), ["native"]);
    }

    #[test]
    fn test_complete_items_does_not_offer_a_typed_top_or_a_period() {
        assert_eq!(
            complete_end("items last "),
            ["day", "week", "month", "year"]
        );
        assert_eq!(complete_end("items last week "), ["top", "find"]);
        assert_eq!(complete_end("items 2026-08-28 "), ["top", "find"]);
        assert_eq!(
            complete_end("items from 2026-01-01 "),
            ["top", "find", "to"]
        );
        assert_eq!(
            complete_end("items top 5 "),
            ["day", "week", "month", "year", "last", "find", "from", "to"]
        );
    }

    #[test]
    fn test_complete_items_offers_nothing_after_a_value_word_or_find() {
        for line in [
            "items top ",
            "items find ",
            "items find молоко ",
            "items from ",
            "items to ",
            "items week top ",
        ] {
            assert!(complete_end(line).is_empty(), "{line}");
        }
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
