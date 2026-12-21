use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};

use chrono::NaiveDate;
use rust_decimal::{Decimal, dec};
use uuid::Uuid;

use crate::common::error::{AppError, AppResult};
use crate::common::models::receipt::{
    ParsedItem, ParsedReceipt, Receipt, ReceiptItem, ReceiptReport, ReceiptStatus,
};
use crate::common::models::Account;
use crate::common::state::AppState;

// 'ж' is how OCR reads the multiplier on a blurred photo
const MULTIPLIERS: [char; 8] = ['х', 'Х', 'x', 'X', '*', '×', 'ж', 'Ж'];
const QR_PREFIX: &str = "QR ";
const DOCUMENT_LABEL: &str = "док";
const PAYABLE_LABEL: &str = "итого к оплате";
const PAYABLE_WORDS: &str = "к оплате";
const TOTAL_LABELS: [&str; 3] = [PAYABLE_LABEL, "итого", PAYABLE_WORDS];
const DISCOUNT_SUMMARY: &str = "скидк";
const CARD_LINE_LABEL: &str = "банккарта";
const COLUMN_WORDS: [&str; 8] = [
    "наименование",
    "товар",
    "цена",
    "кол-во",
    "количество",
    "сумма",
    "итого",
    "стоимость",
];
// names start with short numbers ('75 мл', '400г'); a code sharing the name's line is long
const INLINE_CODE_MIN_LEN: usize = 6;
// a name wraps over two or three lines: its own and at most three more
const NAME_MAX_LINES: usize = 4;
pub(crate) const CURRENCY: &str = "BYN";
// baked at build time: the OCR engine lives in the project folder and is never looked up on PATH
const OCR_PROGRAM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tools/detally-ocr/detally-ocr");

fn run_text_extractor(program: &str, args: &[&str], input: &[u8]) -> AppResult<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AppError::Internal(format!("cannot spawn {program}: {e}")))?;

    // a broken pipe here means the program rejected the input and exited early
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input)
        .map_err(|e| AppError::BadRequest(format!("{program} did not accept the file: {e}")))?;

    let output = child
        .wait_with_output()
        .map_err(|e| AppError::Internal(format!("{program} wait failed: {e}")))?;

    if !output.status.success() {
        return Err(AppError::BadRequest(format!(
            "{program} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    String::from_utf8(output.stdout)
        .map_err(|_| AppError::BadRequest(format!("{program} output is not UTF-8")))
}

fn extract_pdf_text(pdf: &[u8]) -> AppResult<String> {
    run_text_extractor("pdftotext", &["-layout", "-", "-"], pdf)
}

pub fn extract_image_text(image: &[u8]) -> AppResult<String> {
    run_text_extractor(OCR_PROGRAM, &[], image)
}

fn extract_html_text(html: &str) -> AppResult<String> {
    // ASCII lowercase keeps byte offsets identical to the original, so the
    // slices below always land on UTF-8 char boundaries
    let lowered = html.to_ascii_lowercase();
    let mut lines: Vec<String> = Vec::new();
    let mut rest = 0usize;
    while let Some(open) = find_pre_open(&lowered[rest..]) {
        let open = rest + open;
        let Some(tag_end) = find_tag_close(&lowered[open..]) else {
            break;
        };
        let content_start = open + tag_end + 1;
        let Some(close) = lowered[content_start..].find("</pre") else {
            break;
        };
        let content = decode_entities(&strip_tags(&html[content_start..content_start + close]));
        for line in content.lines() {
            let line = line.trim();
            if !line.is_empty() {
                lines.push(line.to_string());
            }
        }
        rest = content_start + close;
    }
    if lines.is_empty() {
        return Err(AppError::BadRequest("no <pre> blocks in HTML receipt".into()));
    }
    Ok(lines.join("\n"))
}

fn find_pre_open(s: &str) -> Option<usize> {
    s.as_bytes()
        .windows(5)
        .enumerate()
        .find(|(_, w)| {
            w[..4].eq_ignore_ascii_case(b"<pre")
                && matches!(w[4], b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')
        })
        .map(|(i, _)| i)
}

// the tag's closing '>', ignoring '>' inside quoted attribute values
fn find_tag_close(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, b) in s.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'>' => return Some(i),
            None if b == b'"' || b == b'\'' => quote = Some(b),
            _ => {}
        }
    }
    None
}

// '<' opens a tag only before an ASCII letter, '/' or '!' (HTML tag-open
// state); anything else is literal text like '3 < 5'
fn is_tag_start(rest: &[u8]) -> bool {
    matches!(rest.get(1), Some(b) if b.is_ascii_alphabetic() || *b == b'/' || *b == b'!')
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(lt) = rest.find('<') {
        let (before, from_lt) = rest.split_at(lt);
        out.push_str(before);
        if !is_tag_start(from_lt.as_bytes()) {
            out.push('<');
            rest = &from_lt[1..];
            continue;
        }
        let Some(tag_end) = find_tag_close(from_lt) else {
            break;
        };
        rest = &from_lt[tag_end + 1..];
    }
    out.push_str(rest);
    out
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        match decode_entity(tail) {
            Some((text, consumed)) => {
                out.push_str(&text);
                rest = &tail[consumed..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(tail: &str) -> Option<(String, usize)> {
    let end = tail.find(';')?;
    if end == 0 || end > 11 {
        return None;
    }
    let body = &tail[1..end];
    let decoded = match body {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        "nbsp" => " ".to_string(),
        _ => {
            let code = body
                .strip_prefix("#x")
                .or_else(|| body.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| body.strip_prefix('#').and_then(|dec| dec.parse::<u32>().ok()))
                .and_then(char::from_u32)?;
            code.to_string()
        }
    };
    Some((decoded, end + 1))
}

struct PricedItem {
    code: String,
    name: String,
    unit_price: Decimal,
    quantity: Decimal,
    line_total: Decimal,
}

impl PricedItem {
    fn finish(self, discount: Decimal) -> ParsedItem {
        ParsedItem {
            code: self.code,
            name: self.name,
            unit_price: self.unit_price,
            quantity: self.quantity,
            discount,
            total: self.line_total + discount,
        }
    }
}

enum State {
    Idle(Vec<String>),
    ExpectName(String),
    ExpectPrice { code: String, name: Vec<String> },
    ExpectDiscount(PricedItem),
}

fn idle_state(line: &str, mut name_lines: Vec<String>) -> State {
    if is_item_code(line) {
        return State::ExpectName(line.to_string());
    }
    if let Some((head, unit_price, quantity, line_total)) = split_price_tail(line) {
        // a stray price line (e.g. pdftotext line-wrap) must not reject the
        // whole receipt; genuinely broken blocks still fail the total check
        let Some((code, name)) = item_identity(&head, &mut name_lines) else {
            return State::Idle(Vec::new());
        };
        return State::ExpectDiscount(PricedItem {
            code,
            name,
            unit_price,
            quantity,
            line_total,
        });
    }
    if is_document_line(line) || is_column_header(line) {
        return State::Idle(Vec::new());
    }
    name_lines.push(line.to_string());
    State::Idle(name_lines)
}

// what stands before an item's price: nothing, a lone code, or the item's own
// text led by its code here or on the first buffered line of a wrapped name
fn item_identity(head: &str, name_lines: &mut Vec<String>) -> Option<(String, String)> {
    if head.is_empty() {
        // Sosedi prints a column header above item 1, so only the last buffered line is the name
        return name_lines.pop().map(|name| (String::new(), name));
    }
    if is_item_code(head) {
        return (!name_lines.is_empty()).then(|| (head.to_string(), name_lines.join(" ")));
    }
    let (mut code, head) = split_leading_code(head);
    if code.is_empty() {
        let Some(first) = name_lines.first_mut() else {
            return Some((code, head));
        };
        (code, *first) = split_leading_code(first);
    }
    if code.is_empty() {
        return Some((code, head));
    }
    name_lines.push(head);
    Some((code, name_lines.join(" ")))
}

fn split_leading_code(text: &str) -> (String, String) {
    let Some((code, rest)) = text.split_once(char::is_whitespace) else {
        return (String::new(), text.to_string());
    };
    if code.len() < INLINE_CODE_MIN_LEN || !is_item_code(code) {
        return (String::new(), text.to_string());
    }
    (code.to_string(), rest.trim_start().to_string())
}

pub fn parse_receipt(text: &str) -> AppResult<ParsedReceipt> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !is_rule_line(line))
        .collect();
    let Some(first_label) = lines.iter().position(|line| total_label(line).is_some()) else {
        return Err(AppError::BadRequest("receipt has no total".into()));
    };
    // Euroopt prints an intermediate 'ИТОГО' above the payable line
    let total_index = lines[first_label..]
        .iter()
        .position(|line| total_label(line).is_some_and(is_payable))
        .map_or(first_label, |offset| first_label + offset);

    let mut items: Vec<ParsedItem> = Vec::new();
    // the first block that never got its price: it matters only when the items do not add up
    let mut unpriced: Option<String> = None;
    let mut state = State::Idle(Vec::new());
    for &line in &lines[..first_label] {
        state = match state {
            State::Idle(name_lines) => idle_state(line, name_lines),
            State::ExpectName(code) => match split_price_tail(line) {
                // a receipt or register number on a line of its own is no item code
                // when the next line is an item with a code or a name of its own
                Some((head, ..)) if !head.is_empty() => idle_state(line, Vec::new()),
                _ => State::ExpectPrice {
                    code,
                    name: vec![line.to_string()],
                },
            },
            State::ExpectPrice { code, mut name } => match parse_price_line(line) {
                Some((unit_price, quantity, line_total)) => {
                    State::ExpectDiscount(PricedItem {
                        code,
                        name: join_lines(&name),
                        unit_price,
                        quantity,
                        line_total,
                    })
                }
                // a block that never gets its price is junk when the receipt adds up
                // without it, and an error when it does not
                None if ends_open_block(line) => {
                    unpriced.get_or_insert_with(|| join_lines(&name));
                    idle_state(line, Vec::new())
                }
                None if name.len() >= NAME_MAX_LINES => idle_state(line, Vec::new()),
                None => {
                    name.push(line.to_string());
                    State::ExpectPrice { code, name }
                }
            },
            State::ExpectDiscount(item) => match parse_discount_line(line) {
                Some(discount) => {
                    items.push(item.finish(discount));
                    State::Idle(Vec::new())
                }
                // '1кг' on a line of its own is the unit of the item before, not the start of the next name
                None if is_unit_line(line) => {
                    items.push(item.finish(Decimal::ZERO));
                    State::Idle(Vec::new())
                }
                None => {
                    items.push(item.finish(Decimal::ZERO));
                    idle_state(line, Vec::new())
                }
            },
        };
    }

    match state {
        State::ExpectDiscount(item) => {
            items.push(item.finish(Decimal::ZERO));
        }
        State::ExpectPrice { name, .. } => {
            unpriced.get_or_insert_with(|| join_lines(&name));
        }
        _ => {}
    }
    let total = parse_total(lines[total_index], &lines[total_index + 1..])?;
    if items.is_empty() {
        // the receipt's only block never got its price: name it rather than report no items
        if let Some(item) = unpriced {
            return Err(AppError::BadRequest(format!(
                "cannot parse price line for item '{item}'"
            )));
        }
        return Err(AppError::BadRequest("no items found in receipt".into()));
    }

    let date =
        find_receipt_date(text).ok_or_else(|| AppError::BadRequest("receipt has no date".into()))?;
    let fiscal_id = find_receipt_uid(text)
        .ok_or_else(|| AppError::BadRequest("receipt has no unique id".into()))?;
    let account = if is_paid_by_card(text, &lines[first_label..], total) {
        Account::PaymentCard
    } else {
        Account::Cash
    };

    let mut sum: Decimal = items.iter().map(|i| i.total).sum();
    // a discount printed once at the bottom belongs to the last item, as far as the items then add up
    let bottom_discount: Decimal = lines[first_label..]
        .iter()
        .filter_map(|line| parse_discount_line(line))
        .sum();
    if bottom_discount != Decimal::ZERO
        && let Some(last) = items.last_mut()
        && let Some(discounted) = sum.checked_add(bottom_discount)
        && discounted == total
        && let Some(discount) = last.discount.checked_add(bottom_discount)
        && let Some(item_total) = last.total.checked_add(bottom_discount)
    {
        last.discount = discount;
        last.total = item_total;
        sum = discounted;
    }
    if sum != total {
        if let Some(item) = unpriced {
            return Err(AppError::BadRequest(format!(
                "cannot parse price line for item '{item}'"
            )));
        }
        return Err(AppError::BadRequest(format!(
            "receipt total mismatch: items sum {sum}, receipt total {total}"
        )));
    }

    Ok(ParsedReceipt {
        date,
        account,
        total,
        fiscal_id,
        items,
    })
}

fn is_item_code(line: &str) -> bool {
    !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit())
}

// a line that starts something new, so an open block before it has to stand without a price
fn ends_open_block(line: &str) -> bool {
    is_item_code(line)
        || split_price_tail(line).is_some()
        || is_document_line(line)
        || is_column_header(line)
}

fn is_unit_line(line: &str) -> bool {
    !line.contains(char::is_whitespace) && parse_quantity(line).is_some()
}

// the lines of a wrapped name as one name, without the column spacing of a misread price line
fn join_lines(lines: &[String]) -> String {
    lines
        .iter()
        .flat_map(|line| line.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_rule_line(line: &str) -> bool {
    !line.chars().any(char::is_alphanumeric)
}

fn is_document_line(line: &str) -> bool {
    let lower = line.to_lowercase();
    lower.match_indices(DOCUMENT_LABEL).any(|(start, _)| {
        let before = lower[..start].chars().next_back();
        let after = lower[start + DOCUMENT_LABEL.len()..].chars().next();
        !before.is_some_and(char::is_alphabetic) && !after.is_some_and(char::is_alphabetic)
    })
}

fn is_column_header(line: &str) -> bool {
    line.split_whitespace()
        .filter(|word| {
            let word = word.trim_end_matches(['.', ':', '|']).to_lowercase();
            COLUMN_WORDS.contains(&word.as_str())
        })
        .count() >= 2
}

fn is_paid_by_card(text: &str, payment: &[&str], total: Decimal) -> bool {
    let lower = text.to_lowercase();
    if lower.contains("картой") {
        return true;
    }
    // Euroopt prints a 'Карта "Еплюс"' loyalty block on cash receipts too, so only the
    // 'БАНК.КАРТА' label is matched, while tolerating OCR punctuation noise
    let bank_card_label = lower.lines().any(|line| {
        let compact: String = line
            .chars()
            .filter(|c| !matches!(c, ' ' | '.' | ',' | ';' | ':' | '-'))
            .collect();
        compact.contains(CARD_LINE_LABEL)
    });
    // the card words are read below the total only: an item is called 'Картофель', and on
    // a receipt of one item its line carries the receipt total
    bank_card_label || payment.iter().any(|line| pays_by_card_wording(line, total))
}

// 'Безналичными: 50.15', a bare 'БЕЗНАЛИЧНЫМИ' or 'банковская карта 1.49': the cashless
// word counts unless the sum right after it is zero, the card word only by the receipt total
fn pays_by_card_wording(line: &str, total: Decimal) -> bool {
    let lower = line.to_lowercase();
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    let cashless = tokens
        .iter()
        .position(|token| token.contains("безналичн"))
        .is_some_and(|at| {
            tokens[at + 1..]
                .iter()
                .find_map(|token| parse_amount(token))
                .is_none_or(|amount| amount != Decimal::ZERO)
        });
    cashless
        || (tokens.iter().any(|token| token.contains("карт"))
            && tokens.iter().any(|token| parse_amount(token) == Some(total)))
}

// the unit price, quantity and line total that end an item line, with the text before them
fn split_price_tail(line: &str) -> Option<(String, Decimal, Decimal, Decimal)> {
    let mut tokens: Vec<&str> = line
        .split_whitespace()
        .flat_map(|token| match split_glued_multiplier(token) {
            Some([amount, multiplier, quantity]) => vec![amount, multiplier, quantity],
            None => vec![token],
        })
        .collect();
    // '110,00 x 1,000 110,00 BYN': a currency code may follow the last amount
    if let [.., amount, code] = tokens.as_slice()
        && code.bytes().all(|b| b.is_ascii_alphabetic())
        && parse_amount(amount).is_some()
    {
        tokens.pop();
    }
    let (head, price, quantity, total) = match tokens.as_slice() {
        [head @ .., first, separator, second, total] if is_multiplier_word(separator) => {
            let first_amount = parse_amount(first)?;
            let second_amount = parse_amount(second)?;
            let (price, quantity) =
                price_and_quantity((first, first_amount), (second, second_amount));
            (head, price, quantity, parse_amount(total)?)
        }
        // '4810000000000 x1.000 1.69': a quantity and a line total without a unit price,
        // so a lone long number before such a quantity is the item's code, never its price
        [head @ .., quantity, total]
            if parse_quantity(quantity).is_some_and(|quantity| quantity > Decimal::ZERO)
                && head.last().is_none_or(|before| !is_unit_price(before)) =>
        {
            let quantity = parse_quantity(quantity)?;
            let total = parse_amount(total)?;
            // a quotient that does not fit is no unit price, and '/' would panic
            (head, total.checked_div(quantity)?.round_dp(2), quantity, total)
        }
        [head @ .., price, quantity, total] => {
            (head, parse_amount(price)?, parse_quantity(quantity)?, parse_amount(total)?)
        }
        _ => return None,
    };
    Some((head.join(" "), price, quantity, total))
}

// '50.00x1.000': a multiplier glued between two amounts is a word of its own; a pack
// size in a name ('1*8РУЛ', 'СЛ.1*8РУЛ') is not an amount and keeps its token
fn split_glued_multiplier(token: &str) -> Option<[&str; 3]> {
    let (at, multiplier) = token.char_indices().find(|(_, c)| MULTIPLIERS.contains(c))?;
    let sign_end = at + multiplier.len_utf8();
    let (amount, quantity) = (&token[..at], &token[sign_end..]);
    (amount.contains(['.', ','])
        && parse_amount(amount).is_some()
        && quantity.starts_with(|c: char| c.is_ascii_digit()))
    .then(|| [amount, &token[at..sign_end], quantity])
}

fn is_multiplier_word(word: &str) -> bool {
    let mut chars = word.chars();
    chars.next().is_some_and(|c| chars.next().is_none() && MULTIPLIERS.contains(&c))
}

// '1.000 * 1.49 1.49' prints the quantity first: a price carries kopecks and a quantity
// has three decimals or none, so the operand with exactly two decimals is the price; when
// both or neither fit, the first operand stays the price
fn price_and_quantity(first: (&str, Decimal), second: (&str, Decimal)) -> (Decimal, Decimal) {
    if has_kopecks(second.0) && !has_kopecks(first.0) {
        (second.1, first.1)
    } else {
        (first.1, second.1)
    }
}

fn has_kopecks(token: &str) -> bool {
    token
        .strip_prefix('=')
        .unwrap_or(token)
        .replace(',', ".")
        .split_once('.')
        .is_some_and(|(_, fraction)| fraction.len() == 2)
}

fn is_unit_price(token: &str) -> bool {
    parse_amount(token).is_some() && !(is_item_code(token) && token.len() >= INLINE_CODE_MIN_LEN)
}

// '=1,44': a price row and a total may carry the sign before their amounts
fn parse_amount(token: &str) -> Option<Decimal> {
    token
        .strip_prefix('=')
        .unwrap_or(token)
        .replace(',', ".")
        .parse()
        .ok()
}

// 'x1.000', '*0.486', '1шт' or 'шт×1.000': a bare number is not a quantity, so
// 'code price total' is no price line
fn parse_quantity(token: &str) -> Option<Decimal> {
    let marked = match token.char_indices().find(|(_, c)| !c.is_alphabetic()) {
        Some((unit_end, multiplier)) if MULTIPLIERS.contains(&multiplier) => &token[unit_end..],
        _ => token,
    };
    let (multiplied, rest) = match MULTIPLIERS.iter().find_map(|m| marked.strip_prefix(*m)) {
        Some(rest) => (true, rest),
        None => (false, marked),
    };
    let unit_start = rest.find(char::is_alphabetic).unwrap_or(rest.len());
    let (number, unit) = rest.split_at(unit_start);
    if !(multiplied || !unit.is_empty()) || !unit.chars().all(char::is_alphabetic) {
        return None;
    }
    parse_amount(number)
}

fn parse_price_line(line: &str) -> Option<(Decimal, Decimal, Decimal)> {
    let (head, price, quantity, total) = split_price_tail(line)?;
    head.is_empty().then_some((price, quantity, total))
}

// 'Скидка -0.06', 'Скидка= 0.45' or 'СКИДКА НА СУММУ =0.07-': the sign differs by store, so
// normalize: a discount always reduces the total
fn parse_discount_line(line: &str) -> Option<Decimal> {
    // an item whose name starts with the word ('Скидка дня …') is no discount
    if split_price_tail(line).is_some() {
        return None;
    }
    let lower = line.to_lowercase();
    let start = lower.find(char::is_alphabetic)?;
    if !lower[start..].starts_with(DISCOUNT_SUMMARY) {
        return None;
    }
    let amount = parse_amount(line.split_whitespace().next_back()?.trim_end_matches('-'))?;
    Some(-amount.abs())
}

fn parse_total(line: &str, following: &[&str]) -> AppResult<Decimal> {
    let token = line.split_whitespace().next_back().unwrap_or_default();
    // only a lone label falls back: a misread amount on the label line stays an error
    let lone_label = !TOTAL_LABELS
        .iter()
        .fold(line.to_lowercase(), |lower, label| lower.replace(label, ""))
        .chars()
        .any(char::is_alphanumeric);
    // the last amount of the label line: '110,00 BYN' may carry a currency code after it
    line.split_whitespace()
        .filter_map(parse_amount)
        .next_back()
        .or_else(|| lone_label.then(|| total_after_label(following)).flatten())
        .ok_or_else(|| AppError::BadRequest(format!("cannot parse total '{token}'")))
}

fn is_payable(label: &str) -> bool {
    label.ends_with(PAYABLE_WORDS)
}

// 'ИТОГО СКИДКА -0.50' sums up the discounts of a receipt and is no total,
// unlike 'ИТОГО К ОПЛАТЕ СО СКИДКОЙ 1.79'
fn total_label(line: &str) -> Option<&'static str> {
    let lower = line.to_lowercase();
    let start = lower.find(char::is_alphabetic)?;
    let label = TOTAL_LABELS
        .iter()
        .copied()
        .find(|label| lower[start..].starts_with(label))?;
    let discount_summary = lower[start + label.len()..]
        .trim_start_matches(|c: char| !c.is_alphabetic())
        .starts_with(DISCOUNT_SUMMARY);
    (!discount_summary).then_some(label)
}

// OCR may put the amount on the line after a lone label, and a discounted receipt
// prints its negative 'ИТОГО СКИДКА' summary before the payment line
fn total_after_label(lines: &[&str]) -> Option<Decimal> {
    lines
        .iter()
        .filter_map(|line| parse_amount(line.split_whitespace().next_back()?))
        .find(|amount| *amount >= Decimal::ZERO)
}

fn parse_date_token(token: &str) -> Option<NaiveDate> {
    parse_separated_date(token, b'-').or_else(|| parse_separated_date(token, b'.'))
}

fn parse_separated_date(token: &str, sep: u8) -> Option<NaiveDate> {
    let bytes = token.as_bytes();
    let format = match (sep, bytes.len()) {
        (b'.', 10) => "%d.%m.%Y",
        (b'.', 8) => "%d.%m.%y",
        (b'-', 10) => "%d-%m-%Y",
        (b'-', 8) => "%d-%m-%y",
        _ => return None,
    };
    if bytes[2] != sep || bytes[5] != sep {
        return None;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(i, b)| matches!(i, 2 | 5) || b.is_ascii_digit())
    {
        return None;
    }
    NaiveDate::parse_from_str(token, format).ok()
}

// hh:mm or hh:mm:ss
fn is_time_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    if bytes.len() != 5 && bytes.len() != 8 {
        return false;
    }
    if bytes[2] != b':' || (bytes.len() == 8 && bytes[5] != b':') {
        return false;
    }
    bytes
        .iter()
        .enumerate()
        .all(|(i, b)| matches!(i, 2 | 5) || b.is_ascii_digit())
}

// a date followed by a time is the receipt's own timestamp; bare dates
// (promo footers like 'с 01.09.2026 по 30.09.2026') only win as a fallback
fn find_receipt_date(text: &str) -> Option<NaiveDate> {
    let mut first_plain = None;
    // a dotted time ('20.12.36') parses as a two-digit-year date
    let mut first_short_year = None;
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for (i, token) in tokens.iter().enumerate() {
            let Some(date) = parse_date_token(token) else {
                continue;
            };
            if starts_timestamp(&tokens[i + 1..]) {
                return Some(date);
            }
            let slot = if token.len() == 10 {
                &mut first_plain
            } else {
                &mut first_short_year
            };
            slot.get_or_insert(date);
        }
    }
    first_plain.or(first_short_year)
}

// '03.04.25 09:15:00' or '03.04.25 Время: 09:15:00'
fn starts_timestamp(tokens: &[&str]) -> bool {
    match tokens {
        [label, time, ..] if label.ends_with(':') => is_time_token(time),
        [time, ..] => is_time_token(time),
        _ => false,
    }
}

fn is_qr_fiscal_id(payload: &str) -> bool {
    (16..=40).contains(&payload.len()) && payload.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn find_receipt_uid(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| {
            let payload = line.trim().strip_prefix(QR_PREFIX)?.trim();
            is_qr_fiscal_id(payload).then(|| payload.to_string())
        })
        .or_else(|| text.lines().find_map(|line| printed_fiscal_id(line).map(str::to_string)))
}

// Vision returns the label in any case ('Уи'), so the id keeps its own case
fn printed_fiscal_id(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let after_u = trimmed
        .strip_prefix('У')
        .or_else(|| trimmed.strip_prefix('у'))?;
    let after_ui = after_u
        .strip_prefix('И')
        .or_else(|| after_u.strip_prefix('и'))?;
    if !after_ui.starts_with([' ', ':']) {
        return None;
    }
    let id = after_ui.trim_start_matches([' ', ':']);
    (!id.is_empty()).then_some(id)
}

enum AttachOutcome {
    Attached(Uuid),
    NoMatch,
}

const MATCH_TOLERANCE: Decimal = dec!(1);

async fn try_attach(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user_id: Uuid,
    receipt_id: Uuid,
    date: NaiveDate,
    total: Decimal,
    exact_only: bool,
) -> AppResult<AttachOutcome> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, amount FROM expenses
         WHERE user_id = ? AND date = ? AND kind = 'expense' AND currency = 'BYN'
           AND NOT EXISTS (SELECT 1 FROM receipts r WHERE r.expense_id = expenses.id)
         ORDER BY rowid",
    )
    .bind(user_id.to_string())
    .bind(date)
    .fetch_all(&mut **tx)
    .await?;

    let mut closest: Option<(Decimal, String)> = None;
    for (id, amount) in rows {
        let amount: Decimal = amount
            .parse()
            .map_err(|_| AppError::Database("invalid amount stored in expenses".into()))?;
        let delta = (amount - total).abs();
        if delta.is_zero() {
            return attach_receipt_to_expense(tx, receipt_id, &id).await;
        }
        if exact_only {
            continue;
        }
        let closer = match &closest {
            Some((best, _)) => delta < *best,
            None => true,
        };
        if delta < MATCH_TOLERANCE && closer {
            closest = Some((delta, id));
        }
    }
    match closest {
        Some((_, id)) => attach_receipt_to_expense(tx, receipt_id, &id).await,
        None => Ok(AttachOutcome::NoMatch),
    }
}

async fn attach_receipt_to_expense(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    receipt_id: Uuid,
    expense_id: &str,
) -> AppResult<AttachOutcome> {
    let expense_id: Uuid = expense_id
        .parse()
        .map_err(|_| AppError::Database("invalid expense id stored in expenses".into()))?;
    sqlx::query("UPDATE receipts SET expense_id = ? WHERE id = ?")
        .bind(expense_id.to_string())
        .bind(receipt_id.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(AttachOutcome::Attached(expense_id))
}

async fn insert_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    receipt_id: Uuid,
    user_id: Uuid,
    parsed: &ParsedReceipt,
) -> AppResult<bool> {
    let result = sqlx::query(
        "INSERT INTO receipts (id, user_id, date, total, currency, account, fiscal_id)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (user_id, fiscal_id) DO NOTHING",
    )
    .bind(receipt_id.to_string())
    .bind(user_id.to_string())
    .bind(parsed.date)
    .bind(parsed.total.to_string())
    .bind(CURRENCY)
    .bind(parsed.account.to_string())
    .bind(parsed.fiscal_id.clone())
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected() == 1)
}

async fn insert_receipt_item(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    receipt_id: Uuid,
    position: i64,
    item: &ParsedItem,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO receipt_items (id, receipt_id, position, code, name, unit_price, quantity, discount, total)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(receipt_id.to_string())
    .bind(position)
    .bind(item.code.clone())
    .bind(item.name.clone())
    .bind(item.unit_price.to_string())
    .bind(item.quantity.to_string())
    .bind(item.discount.to_string())
    .bind(item.total.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const RECEIPT_COLUMNS: &str = "id, user_id, expense_id, date, total, currency, account, fiscal_id";

#[derive(Debug, sqlx::FromRow)]
struct ReceiptRow {
    id: String,
    user_id: String,
    expense_id: Option<String>,
    date: NaiveDate,
    total: String,
    currency: String,
    account: String,
    fiscal_id: String,
}

impl ReceiptRow {
    fn into_receipt(self) -> AppResult<Receipt> {
        let bad =
            |field: &str| AppError::Database(format!("invalid {field} stored in receipts"));
        Ok(Receipt {
            id: self.id.parse().map_err(|_| bad("receipt id"))?,
            user_id: self.user_id.parse().map_err(|_| bad("user id"))?,
            expense_id: self
                .expense_id
                .map(|v| v.parse::<Uuid>())
                .transpose()
                .map_err(|_| bad("expense id"))?,
            date: self.date,
            total: self.total.parse().map_err(|_| bad("total"))?,
            currency: self.currency,
            account: self.account.parse().map_err(|_| bad("account"))?,
            fiscal_id: self.fiscal_id,
            items: Vec::new(),
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct ReceiptItemRow {
    receipt_id: String,
    position: i64,
    code: String,
    name: String,
    unit_price: String,
    quantity: String,
    discount: String,
    total: String,
}

impl ReceiptItemRow {
    fn into_receipt_item(self) -> AppResult<ReceiptItem> {
        let bad = |field: &str| {
            AppError::Database(format!("invalid {field} stored in receipt_items"))
        };
        Ok(ReceiptItem {
            receipt_id: self
                .receipt_id
                .parse()
                .map_err(|_| bad("receipt id"))?,
            position: self.position,
            code: self.code,
            name: self.name,
            unit_price: self.unit_price.parse().map_err(|_| bad("unit price"))?,
            quantity: self.quantity.parse().map_err(|_| bad("quantity"))?,
            discount: self.discount.parse().map_err(|_| bad("discount"))?,
            total: self.total.parse().map_err(|_| bad("total"))?,
        })
    }
}

async fn load_items(
    pool: &sqlx::Pool<sqlx::Sqlite>,
    receipt_id: Uuid,
) -> AppResult<Vec<ReceiptItem>> {
    let rows: Vec<ReceiptItemRow> = sqlx::query_as(
        "SELECT receipt_id, position, code, name, unit_price, quantity, discount, total
         FROM receipt_items WHERE receipt_id = ? ORDER BY position",
    )
    .bind(receipt_id.to_string())
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(ReceiptItemRow::into_receipt_item).collect()
}

async fn row_with_items(state: &AppState, row: ReceiptRow) -> AppResult<Receipt> {
    let mut receipt = row.into_receipt()?;
    receipt.items = load_items(&state.pool, receipt.id).await?;
    Ok(receipt)
}

struct ExistingReceipt {
    id: Uuid,
    date: NaiveDate,
    total: Decimal,
    currency: String,
    expense_id: Option<Uuid>,
    item_count: usize,
}

async fn existing_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user_id: Uuid,
    fiscal_id: &str,
) -> AppResult<ExistingReceipt> {
    let bad = |field: &str| AppError::Database(format!("invalid {field} stored in receipts"));
    let row: Option<(String, NaiveDate, String, String, Option<String>, i64)> = sqlx::query_as(
        "SELECT id, date, total, currency, expense_id,
                (SELECT COUNT(*) FROM receipt_items WHERE receipt_id = receipts.id)
         FROM receipts WHERE user_id = ? AND fiscal_id = ?",
    )
    .bind(user_id.to_string())
    .bind(fiscal_id)
    .fetch_optional(&mut **tx)
    .await?;
    // the conflicting row was visible to the INSERT a moment ago; the same tx still sees it
    let Some((id, date, total, currency, expense_id, item_count)) = row else {
        return Err(AppError::Internal(
            "conflicting receipt vanished inside transaction".into(),
        ));
    };
    Ok(ExistingReceipt {
        id: id.parse().map_err(|_| bad("receipt id"))?,
        date,
        total: total.parse().map_err(|_| bad("total"))?,
        currency,
        expense_id: expense_id
            .map(|v| v.parse::<Uuid>())
            .transpose()
            .map_err(|_| bad("expense id"))?,
        item_count: item_count as usize,
    })
}

pub fn looks_like_html(data: &[u8]) -> bool {
    // the Monefy CSV fixture carries a UTF-8 BOM, HTML pages usually do not
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    let start = data
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(data.len());
    let head = &data[start..];
    let head = &head[..head.len().min(256)];
    starts_with_ignore_case(head, b"<!doctype")
        || starts_with_ignore_case(head, b"<html")
        || contains_pre_tag(data)
}

// same delimiter rule as find_pre_open, so a '<premium' in a CSV description
// cannot pull a Monefy export into the HTML branch
fn contains_pre_tag(data: &[u8]) -> bool {
    data.windows(5).any(|w| {
        w[..4].eq_ignore_ascii_case(b"<pre")
            && matches!(w[4], b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')
    })
}

fn starts_with_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.len() >= needle.len() && haystack[..needle.len()].eq_ignore_ascii_case(needle)
}

pub fn looks_like_image(data: &[u8]) -> bool {
    data.starts_with(b"\xFF\xD8\xFF")
        || data.starts_with(b"\x89PNG\r\n\x1A\n")
        || (data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP".as_slice()))
        || is_heif(data)
}

fn is_heif(data: &[u8]) -> bool {
    if data.get(4..8) != Some(b"ftyp".as_slice()) {
        return false;
    }
    // mif1/msf1 are HEIF files that carry no he* brand
    data.get(8..12).is_some_and(|brand| {
        brand.starts_with(b"he") || matches!(brand, b"mif1" | b"msf1")
    })
}

pub async fn import_receipt(
    state: &AppState,
    user_id: Uuid,
    pdf: &[u8],
) -> AppResult<ReceiptReport> {
    let text = extract_pdf_text(pdf)?;
    import_receipt_text(state, user_id, &text).await
}

pub async fn import_html(
    state: &AppState,
    user_id: Uuid,
    html: &str,
) -> AppResult<ReceiptReport> {
    let text = extract_html_text(html)?;
    import_receipt_text(state, user_id, &text).await
}

pub(crate) async fn import_receipt_text(
    state: &AppState,
    user_id: Uuid,
    text: &str,
) -> AppResult<ReceiptReport> {
    let parsed = parse_receipt(text)?;

    let receipt_id = Uuid::new_v4();
    let mut tx = state.pool.begin().await?;
    let report = if insert_receipt(&mut tx, receipt_id, user_id, &parsed).await? {
        for (position, item) in parsed.items.iter().enumerate() {
            insert_receipt_item(&mut tx, receipt_id, position as i64, item).await?;
        }
        let (status, expense_id) = match try_attach(
            &mut tx,
            user_id,
            receipt_id,
            parsed.date,
            parsed.total,
            false,
        )
        .await?
        {
                AttachOutcome::Attached(expense_id) => (ReceiptStatus::Attached, Some(expense_id)),
                AttachOutcome::NoMatch => (ReceiptStatus::Pending, None),
            };
        ReceiptReport {
            status,
            date: parsed.date,
            total: parsed.total,
            currency: CURRENCY.to_string(),
            item_count: parsed.items.len(),
            expense_id,
        }
    } else {
        let existing = existing_receipt(&mut tx, user_id, &parsed.fiscal_id).await?;
        let expense_id = match existing.expense_id {
            Some(expense_id) => Some(expense_id),
            None => {
                match try_attach(
                    &mut tx,
                    user_id,
                    existing.id,
                    existing.date,
                    existing.total,
                    false,
                )
                .await?
                {
                    AttachOutcome::Attached(expense_id) => Some(expense_id),
                    AttachOutcome::NoMatch => None,
                }
            }
        };
        ReceiptReport {
            status: ReceiptStatus::Duplicate,
            date: existing.date,
            total: existing.total,
            currency: existing.currency,
            item_count: existing.item_count,
            expense_id,
        }
    };
    tx.commit().await?;

    Ok(report)
}

pub async fn attach_pending_receipts(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user_id: Uuid,
) -> AppResult<usize> {
    // Exact matches run for every pending receipt before any tolerance match, so an
    // earlier receipt can't tolerance-attach to an expense a later one matches exactly.
    let mut attached = 0;
    for exact_only in [true, false] {
        let rows: Vec<(String, NaiveDate, String)> = sqlx::query_as(
            "SELECT id, date, total FROM receipts WHERE user_id = ? AND expense_id IS NULL ORDER BY rowid",
        )
        .bind(user_id.to_string())
        .fetch_all(&mut **tx)
        .await?;

        for (id, date, total) in rows {
            let receipt_id: Uuid = id
                .parse()
                .map_err(|_| AppError::Database("invalid receipt id stored in receipts".into()))?;
            let total: Decimal = total
                .parse()
                .map_err(|_| AppError::Database("invalid total stored in receipts".into()))?;
            if let AttachOutcome::Attached(_) =
                try_attach(tx, user_id, receipt_id, date, total, exact_only).await?
            {
                attached += 1;
            }
        }
    }
    Ok(attached)
}

pub async fn get_expense_receipt(
    state: &AppState,
    user_id: Uuid,
    expense_id: Uuid,
) -> AppResult<Receipt> {
    let row: Option<ReceiptRow> =
        sqlx::query_as(&format!(
            "SELECT {RECEIPT_COLUMNS} FROM receipts WHERE user_id = ? AND expense_id = ?"
        ))
        .bind(user_id.to_string())
        .bind(expense_id.to_string())
        .fetch_optional(&state.pool)
        .await?;
    match row {
        Some(row) => Ok(row_with_items(state, row).await?),
        None => Err(AppError::NotFound("receipt not found".into())),
    }
}

pub async fn list_receipts(
    state: &AppState,
    user_id: Uuid,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> AppResult<Vec<Receipt>> {
    list_receipts_matching(state, user_id, from, to, false).await
}

pub async fn list_pending_receipts(state: &AppState, user_id: Uuid) -> AppResult<Vec<Receipt>> {
    list_receipts_matching(state, user_id, None, None, true).await
}

async fn list_receipts_matching(
    state: &AppState,
    user_id: Uuid,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    pending_only: bool,
) -> AppResult<Vec<Receipt>> {
    let mut qb = sqlx::QueryBuilder::new(format!(
        "SELECT {RECEIPT_COLUMNS} FROM receipts r WHERE r.user_id = "
    ));
    qb.push_bind(user_id.to_string());
    push_receipt_filters(&mut qb, from, to, pending_only);
    qb.push(if pending_only {
        " ORDER BY r.rowid"
    } else {
        " ORDER BY r.date, r.rowid"
    });
    let rows: Vec<ReceiptRow> = qb.build_query_as().fetch_all(&state.pool).await?;

    let mut qb = sqlx::QueryBuilder::new(
        "SELECT i.receipt_id, i.position, i.code, i.name, i.unit_price, i.quantity, i.discount, i.total
         FROM receipt_items i
         JOIN receipts r ON r.id = i.receipt_id
         WHERE r.user_id = ",
    );
    qb.push_bind(user_id.to_string());
    push_receipt_filters(&mut qb, from, to, pending_only);
    qb.push(" ORDER BY i.position");
    let item_rows: Vec<ReceiptItemRow> = qb.build_query_as().fetch_all(&state.pool).await?;

    let mut items: HashMap<Uuid, Vec<ReceiptItem>> = HashMap::new();
    for row in item_rows {
        let item = row.into_receipt_item()?;
        items.entry(item.receipt_id).or_default().push(item);
    }

    rows.into_iter()
        .map(|row| {
            let mut receipt = row.into_receipt()?;
            receipt.items = items.remove(&receipt.id).unwrap_or_default();
            Ok(receipt)
        })
        .collect()
}

fn push_receipt_filters<'a>(
    qb: &mut sqlx::QueryBuilder<'a, sqlx::Sqlite>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    pending_only: bool,
) {
    if let Some(from) = from {
        qb.push(" AND r.date >= ").push_bind(from);
    }
    if let Some(to) = to {
        qb.push(" AND r.date <= ").push_bind(to);
    }
    if pending_only {
        qb.push(" AND r.expense_id IS NULL");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::config::Config;
    use crate::common::models::dto::ExpensesQuery;
    use crate::common::services::auth_service;
    use crate::common::services::expense_service;
    use rust_decimal::dec;
    use std::ffi::OsStr;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    const RECEIPT_TEXT: &str = r#"                           ООО "ЕВРОТОРГ"
  ООО "ЕВРОТОРГ", МАГАЗИН "ЕВРООПТ", Г.МИНСК,
            УЛ.ПРИМЕРНАЯ, 1
             ДОБРО ПОЖАЛОВАТЬ!
                             УНП 100000001
                          РН СККО 100000002
 --------------------------------------------------------------------------------
Платежный документ                                              N док. 00001
1000001
Яблоко РБ 1кг
1.16                                х 1.072                                  1.24


2000002
Риет-салат "САМОЕ ВРЕМЯ"(ветч/сыр)140г
2.99                       х1                                                2.99


3000003
Хлопья "ГЕРКУЛЕС"(овс.,монастыр.) 500г
3.99                         х1                                              3.99


4000004
Мак.изд. "BONERO" (спагетти) 400г
3.29                          х1                                             3.29

 --------------------------------------------------------------------------------
ИТОГО К ОПЛАТЕ                                                            11.51
ПЛ. КАРТОЙ                                                                11.51
 --------------------------------------------------------------------------------
Кассир: Иванова Анна Петровна
02-11-2026 18:34                                            700-00-4000000

               УИ: 000000000000000000000001




 --------------------------------------------------------------------------------
Карта "Еплюс"
1 БОНУС = 1 КОПЕЙКА
Номер карты:                                               *********00000***
Начислено бонусов:                                             5.50(0.05руб)
Списано бонусов:                                                            0.00
 --------------------------------------------------------------------------------
                            ООО ЕВРОТОРГ
                       магазин =Euroopt PRIME=
                   г. Минск, ул. Примерная, 1
                         Терминал:TERMIN01
                           КАРТ-ЧЕК:00000
                            *ДЛЯ КЛИЕНТА*
                              ОПЛАТА
               02.11.2026                         18:34:39
               КАРТА:**** **** **** 0000
               VISA DEBIT payWaveApp
               A0000000000000
               TC:0000000000000000
               TVR:0000000000                          TSI:0000
               Сумма операции:
                                           11,51 BYN
               RRN:000000000000                      КОД АВТ:000000
               Чек 0000000/UN=0000000
                             КОД:000
                             ОДОБРЕНО
               Личность подтверждена на мобильном
               устройстве.
               ------------------------------------------"#;

    const DISCOUNT_RECEIPT_TEXT: &str = r#"                           ООО "ЕВРОТОРГ"
  ООО "ЕВРОТОРГ", МАГАЗИН "ЕВРООПТ", Г.МИНСК,
            УЛ.ПРИМЕРНАЯ, 1
             ДОБРО ПОЖАЛОВАТЬ!
                             УНП 100000001
                          РН СККО 100000002
 --------------------------------------------------------------------------------
Платежный документ                                              N док. 00002
1000001
[M] Сыр твор"БЕЛЫЙ САЛАТНЫЙ"(слив50%)Сав100г
1.79                      х1                                                 1.79
Скидка                                                                      -0.06

2000002
Лук репчатый (урожай 2026) РБ 1кг
1.95                        х 0.598                                          1.17
Скидка                                                                      -0.05

3000003
Картофель (урожай 2026) РБ 1кг
1.32                       х 1.284                                           1.69
Скидка                                                                      -0.05

4000004
[M] Сметана"МИНСКАЯ МАРКА"(пленка, 15%) 400г
2.64                      х1                                                 2.64
Скидка                                                                      -0.08

5000005
[M] Морс "RICH" (клюква,виноград) 1л
4.99                          х1                                             4.99
Скидка                                                                      -0.15

6000006
[M] Молоко"ОТБОРНОЕ"(3.4-6%пэт)Ясь Бел 930мл
2.92                       х1                                                 2.92
Скидка                                                                      -0.08

 --------------------------------------------------------------------------------
ИТОГО К ОПЛАТЕ                                                            14.73
ПЛ. КАРТОЙ                                                                14.73
ИТОГО СКИДКА                                                                0.47
 --------------------------------------------------------------------------------
Кассир: Иванова Анна Петровна
08-08-2026 19:46                                            700-00-4000000

                УИ: 000000000000000000000002




 --------------------------------------------------------------------------------
Карта "Еплюс"
1 БОНУС = 1 КОПЕЙКА
Номер карты:                                               *********00000***
Начислено бонусов:                                             7.00(0.07руб)
Списано бонусов:                                             47.00(0.47руб)
 --------------------------------------------------------------------------------
                           ООО ЕВРОТОРГ
                      магазин =Euroopt PRIME=
                   г. Минск, ул. Примерная, 1
                        Терминал:TERMIN01
                          КАРТ-ЧЕК:00000
                           *ДЛЯ КЛИЕНТА*
                             ОПЛАТА
               08.08.2026                        19:46:47
               КАРТА:**** **** **** 0000
               VISA DEBIT payWaveApp
               0000000000000
               TC:0000000000000000
               TVR:0000000000                         TSI:0000
               Сумма операции:
                                         14,73 BYN
               RRN:000000000000                    КОД АВТ:000000
               Чек 0000000/UN=0000000
                             КОД:000
                             ОДОБРЕНО
               Личность подтверждена на мобильном
               устройстве.
               ------------------------------------------"#;

    const SOSEDI_RECEIPT_TEXT: &str = r#"    Общество с ограниченной ответственностью
                   "Тестторг"
                Магазин "Соседи"
         г. Минск УЛ. ПРИМЕРНАЯ, 1
УНП 100000000                  РН СККО 100000003
               Платежный документ
                 N док. 00003
────────────────────────────────────────────────
                               Цена Кол-во Итого
ХЛЕБЦЫ ПОЛОЦКИЕ РЖАН.ЭКСТРУЗИОННЫЕ.80Г
                               1.39 *1.000  1.39
МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ
                               0.82 *1.000  0.82
МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ
                               0.82 *1.000  0.82
[M] МОЛОКО ПИТ.УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 3.2% 1Л
                               2.98 *1.000  2.98
[M] МОЛОКО УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 2.5% 1Л
                               2.76 *1.000  2.76
БУМАГА ТУАЛ.СИПТО ВАЙЛЕТ 3-Х СЛ.1*8РУЛ
                               4.99 *1.000  4.99
────────────────────────────────────────────────
ИТОГО К ОПЛАТЕ                             13.76
────────────────────────────────────────────────
Банк. пл. картой:                          13.76
────────────────────────────────────────────────
Кассир: Иванова Анна Петровна 15.09.2026 22:07:09
          УИ 000000000000000000000010
ТЕРМИНАЛ: TEST0001
Сумма                              13,76 BYN"#;

    const SOSEDI_DISCOUNT_RECEIPT_TEXT: &str = r#"    Общество с ограниченной ответственностью
                   "Тестторг"
                Магазин "Соседи"
         г. Минск УЛ. ПРИМЕРНАЯ, 1
УНП 100000000                  РН СККО 100000004
               Платежный документ
                 N док. 00004
────────────────────────────────────────────────
                               Цена Кол-во Итого
ПЕЧЕНЬЕ ОВС. ТЕСТОВОЕ 300Г
                               2.94 *1.000  2.94
ПЕЧЕНЬЕ СПАРТАК ТЕСТОВОЕ 300Г
                               3.94 *1.000  3.94
Скидка= 0.45
П/Ф ЦЫПЛ.БРОЙЛ.ФИЛЕ ТЕСТОВОЕ 1КГ
                              16.99 *0.644 10.94
────────────────────────────────────────────────
ИТОГО К ОПЛАТЕ                             17.37
ИТОГО СКИДКА                                0.45
────────────────────────────────────────────────
Банк. пл. картой:                          17.37
────────────────────────────────────────────────
Кассир: Иванова Анна Петровна 28.08.2026 20:21:53
          УИ 000000000000000000000013
ТЕРМИНАЛ: TEST0001
Сумма                              17,37 BYN"#;

    const MULTILINE_RECEIPT_TEXT: &str = include_str!("../../../tests/fixtures/multiline_receipt.txt");

    const INLINE_RECEIPT_TEXT: &str = r#"ООО "ТЕСТМАРКЕТ"
ПЛАТЕЖНЫЙ ДОКУМЕНТ
Цена Кол-во Итого
1002345 Яблоки сетка 2кг 3.20 *0.847 2,71
1002346 Сок апельсиновый 0,9л 2.99 x1 2,99
1002347 Хлеб цельнозерновой подовый
400г 1.85 1шт 1,85
1002348 Молоко 3.2% 930мл 1.79 1шт 1,79
9,34
ИТОГО К ОПЛАТЕ
БАНК.КАРТА 9,34
Кассир: Иванова Анна Петровна 16.12.2026 19:40:12
УИ 0000000000000000000000B6
"#;

    const SLIP_RECEIPT_TEXT: &str = r#"КАФЕ "ТЕСТКОФЕ"
Заказ: 41
Наименование Цена Кол. Сумма
Латте 3.50 1шт 3.50
Круассан 2.80 2шт 5,60
Чай зелёный 1.50 1шт 1,50
Подытог: 10,60
Итого: 10,60
Наличными 20.00
Сдача 9,40
Дата: 03.04.2025 Время: 09:15:00
УИ 0000000000000000000000B7
"#;

    const SOSEDI_MATCH_CSV: &str = "\
date,account,category,amount,currency,converted amount,currency,description
09/15/2026,Payment card,Food,-13.76,BYN,-13.76,BYN,Sosedi
";

    const MATCH_CSV: &str = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-11.51,BYN,-11.51,BYN,Euroopt
";

    async fn registered_state() -> (AppState, Uuid) {
        let state = AppState::from_config(&Config {
            jwt_secret: "test_secret".into(),
            jwt_expires_in: 3600,
            port: 0,
            database_url: "sqlite::memory:".into(),
        })
        .await
        .unwrap();
        let (_token, user) = auth_service::register(
            &state,
            "user@example.com".into(),
            "password123".into(),
            &state.jwt_secret,
            state.jwt_expires_in,
        )
        .await
        .unwrap();
        (state, user.id)
    }

    fn empty_query() -> ExpensesQuery {
        ExpensesQuery {
            from: None,
            to: None,
            category: None,
            account: None,
            description: None,
            page: None,
            per_page: None,
        }
    }

    fn map_line_containing(receipt: &str, needle: &str, f: impl Fn(&str) -> String) -> String {
        receipt
            .lines()
            .map(|l| {
                if l.contains(needle) {
                    f(l)
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn count_receipts(state: &AppState) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM receipts")
            .fetch_one(&state.pool)
            .await
            .unwrap()
    }

    fn temp_script(name: &str, body: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("detally_{name}_{}", Uuid::new_v4()));
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).unwrap();
        path
    }

    #[test]
    fn test_parse_receipt_extracts_items() {
        let receipt = parse_receipt(RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.items.len(), 4);
        let codes: Vec<&str> = receipt.items.iter().map(|i| i.code.as_str()).collect();
        assert_eq!(codes, vec!["1000001", "2000002", "3000003", "4000004"]);
        let totals: Vec<Decimal> = receipt.items.iter().map(|i| i.total).collect();
        assert_eq!(
            totals,
            vec![dec!(1.24), dec!(2.99), dec!(3.99), dec!(3.29)]
        );
        assert_eq!(receipt.items[0].name, "Яблоко РБ 1кг");
        assert_eq!(
            receipt.items[3].name,
            "Мак.изд. \"BONERO\" (спагетти) 400г"
        );
        assert_eq!(receipt.items[0].unit_price, dec!(1.16));
        assert_eq!(receipt.items[0].quantity, dec!(1.072));
        assert_eq!(receipt.items[1].quantity, dec!(1));
        assert!(receipt.items.iter().all(|i| i.discount == Decimal::ZERO));
        assert_eq!(receipt.total, dec!(11.51));
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 11, 2).unwrap());
        assert_eq!(receipt.account, Account::PaymentCard);
        assert_eq!(receipt.fiscal_id, "000000000000000000000001");
    }

    #[test]
    fn test_parse_receipt_defaults_to_cash_without_card_line() {
        let text = RECEIPT_TEXT.replace("ПЛ. КАРТОЙ", "ПЛ. НАЛИЧНЫМИ");
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.account, Account::Cash);
    }

    #[test]
    fn test_parse_receipt_with_discounts() {
        let receipt = parse_receipt(DISCOUNT_RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.items.len(), 6);
        let totals: Vec<Decimal> = receipt.items.iter().map(|i| i.total).collect();
        assert_eq!(
            totals,
            vec![
                dec!(1.73),
                dec!(1.12),
                dec!(1.64),
                dec!(2.56),
                dec!(4.84),
                dec!(2.84)
            ]
        );
        let discounts: Vec<Decimal> = receipt.items.iter().map(|i| i.discount).collect();
        assert_eq!(
            discounts,
            vec![
                dec!(-0.06),
                dec!(-0.05),
                dec!(-0.05),
                dec!(-0.08),
                dec!(-0.15),
                dec!(-0.08)
            ]
        );
        assert_eq!(receipt.items[0].unit_price, dec!(1.79));
        assert_eq!(receipt.items[1].quantity, dec!(0.598));
        assert_eq!(receipt.total, dec!(14.73));
        assert_eq!(receipt.account, Account::PaymentCard);
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 8, 8).unwrap());
        assert_eq!(receipt.fiscal_id, "000000000000000000000002");
    }

    #[test]
    fn test_parse_receipt_last_item_flushed_at_total() {
        let text = "1000001\nЯблоко РБ 1кг\n1.00            х1            1.00\n\nИТОГО К ОПЛАТЕ                                                            1.00\n02-11-2026 18:34\nУИ: 000000000000000000000003\n";
        let receipt = parse_receipt(text).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].total, dec!(1));
        assert_eq!(receipt.items[0].name, "Яблоко РБ 1кг");
        assert_eq!(receipt.items[0].discount, Decimal::ZERO);
    }

    #[test]
    fn test_parse_receipt_total_mismatch_is_error() {
        let text = map_line_containing(RECEIPT_TEXT, "ИТОГО К ОПЛАТЕ", |l| {
            l.replacen("11.51", "11.52", 1)
        });
        let err = parse_receipt(&text).unwrap_err();
        assert!(err.to_string().contains("total mismatch"));
    }

    #[test]
    fn test_parse_receipt_missing_total_is_error() {
        let text = RECEIPT_TEXT
            .lines()
            .filter(|l| !l.contains("ИТОГО"))
            .collect::<Vec<_>>()
            .join("\n");
        let err = parse_receipt(&text).unwrap_err();
        assert!(err.to_string().contains("no total"));
    }

    #[test]
    fn test_parse_receipt_missing_date_is_error() {
        let text = RECEIPT_TEXT
            .lines()
            .filter(|l| !l.contains("02-11-2026") && !l.contains("02.11.2026"))
            .collect::<Vec<_>>()
            .join("\n");
        let err = parse_receipt(&text).unwrap_err();
        assert!(err.to_string().contains("no date"));
    }

    #[test]
    fn test_parse_receipt_missing_uid_is_error() {
        let text = RECEIPT_TEXT
            .lines()
            .filter(|l| !l.contains("УИ:"))
            .collect::<Vec<_>>()
            .join("\n");
        let err = parse_receipt(&text).unwrap_err();
        assert!(err.to_string().contains("no unique id"));
    }

    #[test]
    fn test_parse_receipt_no_items_is_error() {
        let text = "ООО \"ЕВРОТОРГ\"\nИТОГО К ОПЛАТЕ                    11.51\n02-11-2026 18:34\nУИ: 000000000000000000000004\n";
        let err = parse_receipt(text).unwrap_err();
        assert!(err.to_string().contains("no items"));
    }

    #[test]
    fn test_parse_receipt_bad_price_line_names_item() {
        let text = map_line_containing(RECEIPT_TEXT, "х1", |l| l.replacen("х1", "z1", 1));
        let err = parse_receipt(&text).unwrap_err();
        assert!(err.to_string().contains("Риет-салат"));
    }

    #[test]
    fn test_parse_sosedi_receipt() {
        let receipt = parse_receipt(SOSEDI_RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.items.len(), 6);
        assert!(receipt.items.iter().all(|i| i.code.is_empty()));
        assert_eq!(
            receipt.items[0].name,
            "ХЛЕБЦЫ ПОЛОЦКИЕ РЖАН.ЭКСТРУЗИОННЫЕ.80Г"
        );
        assert_eq!(receipt.items[0].unit_price, dec!(1.39));
        assert_eq!(receipt.items[0].quantity, dec!(1.000));
        let totals: Vec<Decimal> = receipt.items.iter().map(|i| i.total).collect();
        assert_eq!(
            totals,
            vec![
                dec!(1.39),
                dec!(0.82),
                dec!(0.82),
                dec!(2.98),
                dec!(2.76),
                dec!(4.99)
            ]
        );
        assert!(receipt.items.iter().all(|i| i.discount == Decimal::ZERO));
        assert_eq!(receipt.total, dec!(13.76));
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 9, 15).unwrap());
        assert_eq!(receipt.account, Account::PaymentCard);
        assert_eq!(receipt.fiscal_id, "000000000000000000000010");
    }

    #[test]
    fn test_parse_receipt_sosedi_discount_applied() {
        let receipt = parse_receipt(SOSEDI_DISCOUNT_RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.items.len(), 3);
        assert!(receipt.items.iter().all(|i| i.code.is_empty()));
        assert_eq!(receipt.items[0].discount, Decimal::ZERO);
        assert_eq!(receipt.items[1].discount, dec!(-0.45));
        assert_eq!(receipt.items[1].total, dec!(3.49));
        assert_eq!(receipt.items[2].discount, Decimal::ZERO);
        let sum: Decimal = receipt.items.iter().map(|i| i.total).sum();
        assert_eq!(sum, dec!(17.37));
        assert_eq!(receipt.total, dec!(17.37));
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 8, 28).unwrap());
        assert_eq!(receipt.account, Account::PaymentCard);
        assert_eq!(receipt.fiscal_id, "000000000000000000000013");
    }

    #[test]
    fn test_parse_price_line_accepts_star() {
        assert_eq!(
            parse_price_line("1.39 *1.000  1.39"),
            Some((dec!(1.39), dec!(1.000), dec!(1.39)))
        );
        assert_eq!(
            parse_price_line("1.39 * 1.000 1.39"),
            Some((dec!(1.39), dec!(1.000), dec!(1.39)))
        );
    }

    #[test]
    fn test_parse_multiline_receipt() {
        let receipt = parse_receipt(MULTILINE_RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.items.len(), 2);
        let codes: Vec<&str> = receipt.items.iter().map(|i| i.code.as_str()).collect();
        assert_eq!(codes, vec!["4620000000001", "4620000000002"]);
        assert_eq!(
            receipt.items[0].name,
            "Паста зубная мятная, отбеливающая, 75 мл"
        );
        assert_eq!(
            receipt.items[1].name,
            "Гель для стирки концентрат, аромат лаванды, 1 л"
        );
        assert_eq!(receipt.items[0].unit_price, dec!(3.20));
        assert_eq!(receipt.items[0].quantity, dec!(1.000));
        assert_eq!(receipt.items[0].discount, dec!(-0.50));
        assert_eq!(receipt.items[0].total, dec!(2.70));
        assert_eq!(receipt.items[1].unit_price, dec!(7.20));
        assert_eq!(receipt.items[1].quantity, dec!(2.000));
        assert_eq!(receipt.items[1].discount, Decimal::ZERO);
        assert_eq!(receipt.items[1].total, dec!(14.40));
        assert_eq!(receipt.total, dec!(17.10));
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 12, 5).unwrap());
        assert_eq!(receipt.account, Account::PaymentCard);
        assert_eq!(receipt.fiscal_id, "0000000000000000000000A5");
    }

    #[test]
    fn test_parse_multiline_receipt_cash() {
        let text = MULTILINE_RECEIPT_TEXT.replace("БАНК.КАРТА", "НАЛИЧНЫМИ");
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.account, Account::Cash);
    }

    #[test]
    fn test_parse_receipt_bank_card_dot_variants() {
        for payment in ["БАНК,КАРТА", "БАНК. КАРТА", "БАНК КАРТА", "БАНК-КАРТА"] {
            let text = MULTILINE_RECEIPT_TEXT.replace("БАНК.КАРТА", payment);
            let receipt = parse_receipt(&text).unwrap();
            assert_eq!(receipt.account, Account::PaymentCard, "{payment}");
        }
        let text = MULTILINE_RECEIPT_TEXT.replace("БАНК.КАРТА 17.10", "Карта \"Еплюс\"");
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.account, Account::Cash);
    }

    #[test]
    fn test_parse_receipt_total_label_case_insensitive() {
        let text = MULTILINE_RECEIPT_TEXT.replace("ИТОГО К ОПЛАТЕ", "иТоГО К ОПЛАТЕ");
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.total, dec!(17.10));
    }

    #[test]
    fn test_parse_receipt_total_amount_on_next_line() {
        // without a discount the payment line follows the lone label
        let text = MULTILINE_RECEIPT_TEXT
            .replace("Скидка -0.50\n", "")
            .replace("ИТОГО СКИДКА -0.50\n", "")
            .replace("17.10", "17.60")
            .replace(
                "ИТОГО К ОПЛАТЕ 17.60",
                "ИТОГО К ОПЛАТЕ\nБАНК.КАРТА 17.60\n17.60",
            );
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.total, dec!(17.60));
        assert_eq!(receipt.items.len(), 2);

        // with a discount the negative summary sits between the label and the payment line
        let text = MULTILINE_RECEIPT_TEXT.replace("ИТОГО К ОПЛАТЕ 17.10", "ИТОГО К ОПЛАТЕ");
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.total, dec!(17.10));
        assert_eq!(receipt.items.len(), 2);
    }

    #[test]
    fn test_parse_receipt_split_total_skips_mispaired_discount_amount() {
        // the payable amount glued to the next label, the discount to the payment label
        let text = MULTILINE_RECEIPT_TEXT.replace(
            "ИТОГО К ОПЛАТЕ 17.10\nИТОГО СКИДКА -0.50\nБАНК.КАРТА 17.10",
            "ИТОГО К ОПЛАТЕ\nИТОГО СКИДКА 17.10\nБАНК.КАРТА -0.50\n17.10",
        );
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.total, dec!(17.10));
        assert_eq!(receipt.items.len(), 2);
    }

    #[test]
    fn test_parse_receipt_lone_total_label_without_amount_is_error() {
        let without_amounts = MULTILINE_RECEIPT_TEXT
            .replace("ИТОГО СКИДКА -0.50\n", "")
            .replace("БАНК.КАРТА 17.10", "БАНК.КАРТА");
        let err = parse_receipt(&without_amounts.replace("ИТОГО К ОПЛАТЕ 17.10", "ИТОГО К ОПЛАТЕ"))
            .unwrap_err();
        assert!(err.to_string().contains("cannot parse total"), "{err}");

        // a misread amount on the label line is not replaced by a later one
        let misread = MULTILINE_RECEIPT_TEXT.replace("ИТОГО К ОПЛАТЕ 17.10", "ИТОГО К ОПЛАТЕ 17.1О");
        let err = parse_receipt(&misread).unwrap_err();
        assert!(err.to_string().contains("cannot parse total"), "{err}");
    }

    #[test]
    fn test_parse_receipt_split_total_mismatch_is_error() {
        let text = MULTILINE_RECEIPT_TEXT.replace(
            "ИТОГО К ОПЛАТЕ 17.10\nИТОГО СКИДКА -0.50\nБАНК.КАРТА 17.10",
            "ИТОГО К ОПЛАТЕ\n17.20",
        );
        let err = parse_receipt(&text).unwrap_err();
        assert!(err.to_string().contains("total mismatch"), "{err}");
    }

    #[test]
    fn test_total_label() {
        for payable in [
            "ИТОГО К ОПЛАТЕ 17.10",
            "иТоГО К ОПЛАТЕ",
            "- ИТОГО К ОПЛАТЕ 17.10",
            "ИТОГО К ОПЛАТЕ СО СКИДКОЙ 17.10",
        ] {
            assert_eq!(total_label(payable), Some("итого к оплате"), "{payable}");
        }
        for total in ["Итого: 7.40", "ИТОГО", "итого 17,10"] {
            assert_eq!(total_label(total), Some("итого"), "{total}");
        }
        for not_a_total in [
            "ИТОГО СКИДКА -0.50",
            "Цена Кол-во Итого",
            "Подытог: 7.40",
            "Сумма 13,76 BYN",
        ] {
            assert_eq!(total_label(not_a_total), None, "{not_a_total}");
        }
    }

    #[test]
    fn test_parse_receipt_payable_total_line_that_mentions_a_discount() {
        for payable in [
            "ИТОГО К ОПЛАТЕ СО СКИДКОЙ 1.79",
            "ИТОГО К ОПЛАТЕ СО СКИДКОЙ: 1.79",
        ] {
            let text = format!(
                "Хлеб\n1.79 x1.000 1.79\n{payable}\n15.09.2026 22:07\nУИ 0000000000000000000000B8\n"
            );
            assert_eq!(parse_receipt(&text).unwrap().total, dec!(1.79), "{payable}");
        }
    }

    #[test]
    fn test_parse_receipt_bare_total_label() {
        let receipt = parse_receipt(SLIP_RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.items.len(), 3);
        assert!(receipt.items.iter().all(|i| i.code.is_empty()));
        let names: Vec<&str> = receipt.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["Латте", "Круассан", "Чай зелёный"]);
        assert_eq!(receipt.items[1].quantity, dec!(2));
        assert_eq!(receipt.items[1].total, dec!(5.60));
        assert_eq!(receipt.total, dec!(10.60));
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2025, 4, 3).unwrap());
        assert_eq!(receipt.account, Account::Cash);
        assert_eq!(receipt.fiscal_id, "0000000000000000000000B7");
    }

    #[test]
    fn test_parse_receipt_payable_total_wins_over_earlier_total_line() {
        // Euroopt prints an intermediate ИТОГО above ИТОГО К ОПЛАТЕ
        let text = MULTILINE_RECEIPT_TEXT.replace("ИТОГО 17.10", "ИТОГО 18.00");
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.total, dec!(17.10));
        assert_eq!(receipt.items.len(), 2);
    }

    #[test]
    fn test_parse_receipt_name_starts_after_document_line() {
        let text = "ООО \"ТЕСТТОРГ\"\nУНП 100000000 РН СККО 100000005\n-\nПЛАТЕЖНЫЙ ДОКУМЕНТ\nN ДОК. 00005\n-\nСироп ДОКТОР МОМ\nот кашля 200мл\n-\n4620000000003 5.00 x1.000 5.00\n-\nИТОГО К ОПЛАТЕ 5.00\n05.12.2026 10:15\nУИ 0000000000000000000000B5\n";
        let receipt = parse_receipt(text).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].name, "Сироп ДОКТОР МОМ от кашля 200мл");
    }

    #[test]
    fn test_parse_receipt_coded_price_line_without_name_is_dropped() {
        let text = "N ДОК. 00005\n4620000000001 3.20 x1.000 3.20\nИТОГО К ОПЛАТЕ 3.20\n05.12.2026 10:15\nУИ 0000000000000000000000B5\n";
        let err = parse_receipt(text).unwrap_err();
        assert!(err.to_string().contains("no items"));
    }

    #[test]
    fn test_split_price_tail() {
        assert_eq!(
            split_price_tail("1002345 Яблоки сетка 2кг 3.20 *0.847 2,71"),
            Some((
                "1002345 Яблоки сетка 2кг".to_string(),
                dec!(3.20),
                dec!(0.847),
                dec!(2.71)
            ))
        );
        assert_eq!(
            split_price_tail("400г 1.85 1шт 1,85"),
            Some(("400г".to_string(), dec!(1.85), dec!(1), dec!(1.85)))
        );
        for line in [
            "4620000000001 3.20 x1.000 3.20",
            "4620000000001 3.20 x 1.000 3.20",
        ] {
            assert_eq!(
                split_price_tail(line),
                Some((
                    "4620000000001".to_string(),
                    dec!(3.20),
                    dec!(1.000),
                    dec!(3.20)
                )),
                "{line}"
            );
        }
        assert_eq!(
            split_price_tail("5 x2 10"),
            Some((String::new(), dec!(5), dec!(2), dec!(10)))
        );
        for not_an_item in [
            "1002345 3.20 3.20",
            "ИТОГО 17.10",
            "МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ",
            "УНП 100000000 РН СККО 100000003",
        ] {
            assert_eq!(split_price_tail(not_an_item), None, "{not_an_item}");
        }
    }

    #[test]
    fn test_is_column_header() {
        assert!(is_column_header("Цена Кол-во Итого"));
        assert!(is_column_header("Наименование Цена Кол. Сумма"));
        assert!(!is_column_header("Заказ: 41"));
        assert!(!is_column_header("МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ"));
    }

    #[test]
    fn test_parse_inline_receipt() {
        let receipt = parse_receipt(INLINE_RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.items.len(), 4);
        let codes: Vec<&str> = receipt.items.iter().map(|i| i.code.as_str()).collect();
        assert_eq!(codes, vec!["1002345", "1002346", "1002347", "1002348"]);
        let names: Vec<&str> = receipt.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Яблоки сетка 2кг",
                "Сок апельсиновый 0,9л",
                "Хлеб цельнозерновой подовый 400г",
                "Молоко 3.2% 930мл",
            ]
        );
        assert_eq!(receipt.items[0].unit_price, dec!(3.20));
        assert_eq!(receipt.items[0].quantity, dec!(0.847));
        assert_eq!(receipt.items[0].total, dec!(2.71));
        assert_eq!(receipt.items[3].quantity, dec!(1));
        assert_eq!(receipt.total, dec!(9.34));
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 12, 16).unwrap());
        assert_eq!(receipt.account, Account::PaymentCard);
        assert_eq!(receipt.fiscal_id, "0000000000000000000000B6");
    }

    #[test]
    fn test_parse_price_line_accepts_multiplication_sign() {
        assert_eq!(
            parse_price_line("7.20 ×2.000 14.40"),
            Some((dec!(7.20), dec!(2.000), dec!(14.40)))
        );
        assert_eq!(
            parse_price_line("7.20 × 2.000 14.40"),
            Some((dec!(7.20), dec!(2.000), dec!(14.40)))
        );
    }

    #[test]
    fn test_parse_quantity_prefix_or_unit_suffix() {
        assert_eq!(parse_quantity("*0.486"), Some(dec!(0.486)));
        assert_eq!(parse_quantity("х1"), Some(dec!(1)));
        assert_eq!(parse_quantity("×2.500"), Some(dec!(2.500)));
        assert_eq!(parse_quantity("1шт"), Some(dec!(1)));
        assert_eq!(parse_quantity("2шт"), Some(dec!(2)));
        for not_a_quantity in ["z1", "2", "шт"] {
            assert_eq!(parse_quantity(not_a_quantity), None, "{not_a_quantity}");
        }
    }

    #[test]
    fn test_parse_price_line_accepts_comma_and_unit_quantity() {
        assert_eq!(
            parse_price_line("7.80 *0.486 3,79"),
            Some((dec!(7.80), dec!(0.486), dec!(3.79)))
        );
        assert_eq!(
            parse_price_line("7.40 1шт 7.40"),
            Some((dec!(7.40), dec!(1), dec!(7.40)))
        );
        // a bare number is not a quantity, so 'code price total' stays out of the price lines
        assert_eq!(parse_price_line("1002345 3.20 3.20"), None);
        assert_eq!(parse_price_line("2.99 z1 2.99"), None);
    }

    #[test]
    fn test_parse_receipt_total_with_comma() {
        let text = MULTILINE_RECEIPT_TEXT.replace("ИТОГО К ОПЛАТЕ 17.10", "ИТОГО К ОПЛАТЕ 17,10");
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.total, dec!(17.10));
    }

    #[test]
    fn test_find_receipt_uid_prefers_qr_payload() {
        let text = "УИ O00OOOOOOOOOOOOOOOOOOOOOA5\nQR 0000000000000000000000A5\n";
        assert_eq!(
            find_receipt_uid(text).as_deref(),
            Some("0000000000000000000000A5")
        );
    }

    #[test]
    fn test_find_receipt_uid_rejects_qr_payload_that_is_not_an_id() {
        for payload in [
            "https://example.invalid/check",
            "PROMO2026",
            "0000 0000 0000 0000",
        ] {
            let text = format!("УИ 0000000000000000000000A5\nQR {payload}\n");
            assert_eq!(
                find_receipt_uid(&text).as_deref(),
                Some("0000000000000000000000A5"),
                "{payload}"
            );
        }
        let too_long = format!("QR {}\n", "A".repeat(41));
        assert_eq!(find_receipt_uid(&too_long), None);
    }

    #[test]
    fn test_find_receipt_uid_qr_without_printed_id() {
        let text = "ЧЕК: 1.1.58\nQR 0000000000000000000000A5\n";
        assert_eq!(
            find_receipt_uid(text).as_deref(),
            Some("0000000000000000000000A5")
        );
    }

    #[test]
    fn test_find_receipt_uid_ignores_label_case() {
        assert_eq!(
            find_receipt_uid("Уи 0000000000000000000000B6").as_deref(),
            Some("0000000000000000000000B6")
        );
        assert_eq!(
            find_receipt_uid("уи: 0000000000000000000000B7").as_deref(),
            Some("0000000000000000000000B7")
        );
        assert_eq!(find_receipt_uid("УИКЭНД 6.00 1шт 6,00"), None);
    }

    #[tokio::test]
    async fn test_import_receipt_text_misread_uid_dedups_by_qr() {
        let (state, user_id) = registered_state().await;
        let text = format!("{MULTILINE_RECEIPT_TEXT}QR 0000000000000000000000A5");
        let misread = text.replace(
            "УИ 0000000000000000000000A5",
            "УИ O00OOOOOOOOOOOOOOOOOOOOOA5",
        );
        let first = import_receipt_text(&state, user_id, &text).await.unwrap();
        let second = import_receipt_text(&state, user_id, &misread).await.unwrap();
        assert_eq!(first.status, ReceiptStatus::Pending);
        assert_eq!(second.status, ReceiptStatus::Duplicate);
        assert_eq!(count_receipts(&state).await, 1);
    }

    #[test]
    fn test_parse_discount_line_label_variants() {
        assert_eq!(parse_discount_line("Скидка -0.06"), Some(dec!(-0.06)));
        assert_eq!(parse_discount_line("Скидка= 0.45"), Some(dec!(-0.45)));
        assert_eq!(parse_discount_line("СКИДКА: 0.45"), Some(dec!(-0.45)));
        assert_eq!(parse_discount_line("Скидка -0,06"), Some(dec!(-0.06)));
        assert_eq!(parse_discount_line("ИТОГО СКИДКА 0.45"), None);
        assert_eq!(parse_discount_line("Скидка 0.45 мусор"), None);
    }

    #[test]
    fn test_parse_receipt_ignores_stray_price_line() {
        let text = "1.00 *1.000 1.00\nХлеб\n1.00 *1.000 1.00\nИТОГО К ОПЛАТЕ 1.00\n15.09.2026 22:07\nУИ 000000000000000000000011\n";
        let receipt = parse_receipt(text).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].name, "Хлеб");
        assert_eq!(receipt.items[0].total, dec!(1));
    }

    #[test]
    fn test_parse_receipt_codeless_discount_applied() {
        let text = "Хлеб\n1.00 *1.000 1.00\nСкидка -0.06\nИТОГО К ОПЛАТЕ 0.94\n15.09.2026 22:07\nУИ 000000000000000000000012\n";
        let receipt = parse_receipt(text).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].name, "Хлеб");
        assert_eq!(receipt.items[0].code, "");
        assert_eq!(receipt.items[0].discount, dec!(-0.06));
        assert_eq!(receipt.items[0].total, dec!(0.94));
    }

    #[test]
    fn test_extract_pdf_text_fixture_parses_receipt() {
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let text = extract_pdf_text(pdf).unwrap();
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.items.len(), 4);
        let sum: Decimal = receipt.items.iter().map(|i| i.total).sum();
        assert_eq!(sum, dec!(11.51));
        assert_eq!(receipt.fiscal_id, "0000000000000000000000A1");
    }

    #[test]
    fn test_extract_pdf_text_fixture_parses_receipt_with_discounts() {
        let pdf = include_bytes!("../../../tests/fixtures/check2.pdf");
        let text = extract_pdf_text(pdf).unwrap();
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.items.len(), 6);
        let sum: Decimal = receipt.items.iter().map(|i| i.total).sum();
        assert_eq!(sum, dec!(14.73));
        assert_eq!(receipt.fiscal_id, "0000000000000000000000A2");
    }

    #[test]
    fn test_extract_html_text_fixture_parses_receipt() {
        let html = include_bytes!("../../../tests/fixtures/check3.html");
        let text = extract_html_text(std::str::from_utf8(html).unwrap()).unwrap();
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.items.len(), 6);
        let sum: Decimal = receipt.items.iter().map(|i| i.total).sum();
        assert_eq!(sum, dec!(13.76));
        assert_eq!(receipt.fiscal_id, "0000000000000000000000A3");
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 9, 15).unwrap());
        assert_eq!(receipt.account, Account::PaymentCard);
    }

    #[test]
    fn test_extract_html_text_fixture_parses_receipt_with_discount() {
        let html = include_bytes!("../../../tests/fixtures/check4.html");
        let text = extract_html_text(std::str::from_utf8(html).unwrap()).unwrap();
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.items.len(), 3);
        let sum: Decimal = receipt.items.iter().map(|i| i.total).sum();
        assert_eq!(sum, dec!(17.37));
        assert_eq!(receipt.items[1].discount, dec!(-0.45));
        assert_eq!(receipt.items[1].total, dec!(3.49));
        assert_eq!(receipt.fiscal_id, "0000000000000000000000A4");
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 8, 28).unwrap());
        assert_eq!(receipt.account, Account::PaymentCard);
    }

    #[test]
    fn test_extract_html_text_without_pre_is_error() {
        let err = extract_html_text("<html><body><p>hello</p></body></html>").unwrap_err();
        assert!(err.to_string().contains("no <pre> blocks"));
    }

    #[test]
    fn test_extract_html_text_strips_tags_and_decodes_entities() {
        let html = "<div><PRE>Товар &amp; <b>упаковка</b> &#65;&#x42;</PRE><pre>  </pre></div>";
        let text = extract_html_text(html).unwrap();
        assert_eq!(text, "Товар & упаковка AB");
    }

    #[test]
    fn test_extract_html_text_keeps_line_per_pre_block() {
        let html = "<pre>line one</pre><img src=\"x\"><pre>line two</pre>";
        let text = extract_html_text(html).unwrap();
        assert_eq!(text, "line one\nline two");
    }

    #[test]
    fn test_extract_html_text_keeps_bare_angle_brackets() {
        let html = "<pre>3 > 2 & 4 < 5 товаров</pre>";
        assert_eq!(extract_html_text(html).unwrap(), "3 > 2 & 4 < 5 товаров");
    }

    #[test]
    fn test_extract_html_text_attribute_with_gt() {
        let html = "<pre class=\"a>b\">line one</pre>";
        assert_eq!(extract_html_text(html).unwrap(), "line one");
    }

    #[test]
    fn test_find_receipt_date_prefers_timestamp_over_promo_dates() {
        let text =
            "Акция с 01.09.2026 по 30.09.2026\nКассир: Иванова 15.09.2026 22:07:09\n";
        assert_eq!(
            find_receipt_date(text),
            NaiveDate::from_ymd_opt(2026, 9, 15)
        );
    }

    #[test]
    fn test_find_receipt_date_falls_back_to_bare_date() {
        assert_eq!(
            find_receipt_date("Чек от 02-11-2026 без времени"),
            NaiveDate::from_ymd_opt(2026, 11, 2)
        );
        assert_eq!(find_receipt_date("нет даты"), None);
    }

    #[test]
    fn test_find_receipt_date_accepts_two_digit_year() {
        assert_eq!(
            find_receipt_date("Чек от 03.04.25"),
            NaiveDate::from_ymd_opt(2025, 4, 3)
        );
        assert_eq!(
            find_receipt_date("Чек от 03-04-25"),
            NaiveDate::from_ymd_opt(2025, 4, 3)
        );
        assert_eq!(
            find_receipt_date("Продаётся до 31.12.2026\nЧек от 03.04.25"),
            NaiveDate::from_ymd_opt(2026, 12, 31)
        );
    }

    #[test]
    fn test_find_receipt_date_tolerates_time_label() {
        assert_eq!(
            find_receipt_date("Акция с 01.09.2026 по 30.09.2026\nДата: 03.04.25 Время: 09:15:00"),
            NaiveDate::from_ymd_opt(2025, 4, 3)
        );
        assert_eq!(
            find_receipt_date("Акция с 01.09.2026 до 23:59\nКассир: Иванова 15.09.2026 22:07:09"),
            NaiveDate::from_ymd_opt(2026, 9, 15)
        );
    }

    #[test]
    fn test_looks_like_html() {
        assert!(looks_like_html(b"<!DOCTYPE html>\n<html lang=\"ru\">"));
        assert!(looks_like_html(b"\xEF\xBB\xBF<!doctype html>"));
        assert!(looks_like_html(b"<html>"));
        assert!(looks_like_html(b"junk with <PRE class=\"x\"> inside"));
        assert!(looks_like_html(b"junk <pre\nmore junk"));
        assert!(!looks_like_html(b"%PDF-1.7 definitely not html"));
        assert!(!looks_like_html(include_bytes!(
            "../../../tests/fixtures/monefy.csv"
        )));
        assert!(!looks_like_html(b"date,account,category,amount"));
        assert!(!looks_like_html(
            b"date,account,category,amount,currency,converted amount,currency,description\n\
              4/22/2026,Cash,Food,-17.26,BYN,-17.26,BYN,<premium coffee>"
        ));
        assert!(!looks_like_html(b""));
    }

    #[tokio::test]
    async fn test_import_receipt_without_expense_is_pending() {
        let (state, user_id) = registered_state().await;
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let report = import_receipt(&state, user_id, pdf).await.unwrap();
        assert_eq!(
            report,
            ReceiptReport {
                status: ReceiptStatus::Pending,
                date: NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
                total: dec!(11.51),
                currency: "BYN".into(),
                item_count: 4,
                expense_id: None,
            }
        );
        assert_eq!(
            expense_service::count_expenses(&state, user_id, &empty_query())
                .await
                .unwrap(),
            0
        );
        let pending = list_pending_receipts(&state, user_id).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].items.len(), 4);
        let sum: Decimal = pending[0].items.iter().map(|i| i.total).sum();
        assert_eq!(sum, dec!(11.51));
    }

    #[tokio::test]
    async fn test_import_receipt_attaches_to_matching_expense() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, MATCH_CSV)
            .await
            .unwrap();
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let report = import_receipt(&state, user_id, pdf).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Attached);
        let expense_id = report.expense_id.unwrap();
        assert_eq!(
            expense_service::count_expenses(&state, user_id, &empty_query())
                .await
                .unwrap(),
            1
        );
        let receipt = get_expense_receipt(&state, user_id, expense_id)
            .await
            .unwrap();
        assert_eq!(receipt.items.len(), 4);
        assert_eq!(receipt.items[0].name, "Яблоко РБ 1кг");
        assert_eq!(receipt.items[0].unit_price, dec!(1.16));
        assert_eq!(receipt.items[0].quantity, dec!(1.072));
        assert!(list_pending_receipts(&state, user_id)
            .await
            .unwrap()
            .is_empty());
    }

    #[test]
    fn test_parse_receipt_amount_scale_variant_matches() {
        let receipt = parse_receipt(RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.total, dec!(11.510));
    }

    fn sosedi_html() -> &'static str {
        std::str::from_utf8(include_bytes!("../../../tests/fixtures/check3.html")).unwrap()
    }

    fn sosedi_discount_html() -> &'static str {
        std::str::from_utf8(include_bytes!("../../../tests/fixtures/check4.html")).unwrap()
    }

    #[tokio::test]
    async fn test_import_html_without_expense_is_pending() {
        let (state, user_id) = registered_state().await;
        let report = import_html(&state, user_id, sosedi_html()).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Pending);
        assert_eq!(report.date, NaiveDate::from_ymd_opt(2026, 9, 15).unwrap());
        assert_eq!(report.total, dec!(13.76));
        assert_eq!(report.currency, "BYN");
        assert_eq!(report.item_count, 6);
        assert_eq!(report.expense_id, None);
        let pending = list_pending_receipts(&state, user_id).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].items.len(), 6);
    }

    #[tokio::test]
    async fn test_import_html_sosedi_discount_is_pending() {
        let (state, user_id) = registered_state().await;
        let report = import_html(&state, user_id, sosedi_discount_html())
            .await
            .unwrap();
        assert_eq!(report.status, ReceiptStatus::Pending);
        assert_eq!(report.date, NaiveDate::from_ymd_opt(2026, 8, 28).unwrap());
        assert_eq!(report.total, dec!(17.37));
        assert_eq!(report.currency, "BYN");
        assert_eq!(report.item_count, 3);
        assert_eq!(report.expense_id, None);
        let pending = list_pending_receipts(&state, user_id).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].items[1].discount, dec!(-0.45));
        assert_eq!(pending[0].items[1].total, dec!(3.49));
    }

    #[tokio::test]
    async fn test_import_html_attaches_to_matching_expense() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, SOSEDI_MATCH_CSV)
            .await
            .unwrap();
        let report = import_html(&state, user_id, sosedi_html()).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Attached);
        let expense_id = report.expense_id.unwrap();
        let receipt = get_expense_receipt(&state, user_id, expense_id)
            .await
            .unwrap();
        assert_eq!(receipt.items.len(), 6);
        assert!(receipt.items.iter().all(|i| i.code.is_empty()));
        assert_eq!(receipt.items[0].unit_price, dec!(1.39));
        assert!(list_pending_receipts(&state, user_id)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn test_import_html_duplicate_fiscal_id() {
        let (state, user_id) = registered_state().await;
        let first = import_html(&state, user_id, sosedi_html()).await.unwrap();
        let second = import_html(&state, user_id, sosedi_html()).await.unwrap();
        assert_eq!(first.status, ReceiptStatus::Pending);
        assert_eq!(second.status, ReceiptStatus::Duplicate);
        assert_eq!(second.item_count, 6);
        assert_eq!(count_receipts(&state).await, 1);
    }

    #[tokio::test]
    async fn test_import_receipt_duplicate_fiscal_id() {
        let (state, user_id) = registered_state().await;
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let first = import_receipt(&state, user_id, pdf).await.unwrap();
        let second = import_receipt(&state, user_id, pdf).await.unwrap();
        assert_eq!(first.status, ReceiptStatus::Pending);
        assert_eq!(second.status, ReceiptStatus::Duplicate);
        assert_eq!(second.item_count, 4);
        assert_eq!(count_receipts(&state).await, 1);
    }

    #[tokio::test]
    async fn test_duplicate_reupload_attaches_to_freed_expense() {
        let (state, user_id) = registered_state().await;
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-11.51,BYN,-11.51,BYN,Euroopt
11/2/2026,Payment card,Groceries,-11.51,BYN,-11.51,BYN,Euroopt again
";
        expense_service::import_csv(&state, user_id, csv)
            .await
            .unwrap();
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let report = import_receipt(&state, user_id, pdf).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Attached);
        let first_expense = report.expense_id.unwrap();

        expense_service::delete_expense(&state, user_id, first_expense)
            .await
            .unwrap();

        let report = import_receipt(&state, user_id, pdf).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Duplicate);
        let second_expense = report.expense_id.unwrap();
        assert_ne!(first_expense, second_expense);
        assert!(list_pending_receipts(&state, user_id)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn test_list_pending_receipts_groups_items_per_receipt() {
        let (state, user_id) = registered_state().await;
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let pdf2 = include_bytes!("../../../tests/fixtures/check2.pdf");
        import_receipt(&state, user_id, pdf).await.unwrap();
        import_receipt(&state, user_id, pdf2).await.unwrap();
        let pending = list_pending_receipts(&state, user_id).await.unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].items.len(), 4);
        assert_eq!(pending[1].items.len(), 6);
        let sum: Decimal = pending[0].items.iter().map(|i| i.total).sum();
        assert_eq!(sum, dec!(11.51));
        let sum: Decimal = pending[1].items.iter().map(|i| i.total).sum();
        assert_eq!(sum, dec!(14.73));
    }

    const CHECK3_HTML: &str = include_str!("../../../tests/fixtures/check3.html");
    const CHECK4_HTML: &str = include_str!("../../../tests/fixtures/check4.html");

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    async fn import_html_receipts(state: &AppState, user_id: Uuid) -> Uuid {
        expense_service::import_csv(state, user_id, SOSEDI_MATCH_CSV)
            .await
            .unwrap();
        let expense = expense_service::get_user_expenses(state, user_id, None, None, None)
            .await
            .unwrap()
            .remove(0);
        import_html(state, user_id, CHECK3_HTML).await.unwrap();
        import_html(state, user_id, CHECK4_HTML).await.unwrap();
        expense.id
    }

    #[tokio::test]
    async fn test_list_receipts_includes_pending_and_attached_in_date_order() {
        let (state, user_id) = registered_state().await;
        let expense_id = import_html_receipts(&state, user_id).await;

        let receipts = list_receipts(&state, user_id, None, None)
            .await
            .unwrap();
        assert_eq!(
            receipts.iter().map(|r| r.date).collect::<Vec<_>>(),
            [date(2026, 8, 28), date(2026, 9, 15)]
        );
        assert_eq!(receipts[0].expense_id, None);
        assert_eq!(receipts[0].total, dec!(17.37));
        assert_eq!(receipts[0].items.len(), 3);
        assert_eq!(receipts[1].expense_id, Some(expense_id));
        assert_eq!(receipts[1].items.len(), 6);
        assert_eq!(receipts[1].items[5].position, 5);
    }

    #[tokio::test]
    async fn test_list_receipts_date_filters() {
        let (state, user_id) = registered_state().await;
        import_html_receipts(&state, user_id).await;

        let receipts = list_receipts(&state, user_id, Some(date(2026, 9, 1)), None)
            .await
            .unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].date, date(2026, 9, 15));
        assert_eq!(receipts[0].items.len(), 6);

        let receipts = list_receipts(&state, user_id, None, Some(date(2026, 8, 31)))
            .await
            .unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].date, date(2026, 8, 28));
        assert_eq!(receipts[0].items.len(), 3);

        let receipts = list_receipts(
            &state,
            user_id,
            Some(date(2026, 9, 15)),
            Some(date(2026, 9, 15)),
        )
        .await
        .unwrap();
        assert_eq!(receipts.len(), 1);

        let receipts = list_receipts(&state, user_id, Some(date(2026, 10, 1)), None)
            .await
            .unwrap();
        assert!(receipts.is_empty());
    }

    #[tokio::test]
    async fn test_list_receipts_scopes_to_user() {
        let (state, user_id) = registered_state().await;
        import_html_receipts(&state, user_id).await;
        let (_token, other) = auth_service::register(
            &state,
            "other@example.com".into(),
            "password123".into(),
            &state.jwt_secret,
            state.jwt_expires_in,
        )
        .await
        .unwrap();

        let receipts = list_receipts(&state, other.id, None, None)
            .await
            .unwrap();
        assert!(receipts.is_empty());
    }

    #[tokio::test]
    async fn test_import_receipt_ignores_income_and_non_byn() {
        let (state, user_id) = registered_state().await;
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,11.51,BYN,11.51,BYN,Refund
11/2/2026,Payment card,Food,-11.51,USD,-11.51,USD,Euroopt
";
        expense_service::import_csv(&state, user_id, csv)
            .await
            .unwrap();
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let report = import_receipt(&state, user_id, pdf).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Pending);
        assert_eq!(count_receipts(&state).await, 1);
    }

    #[tokio::test]
    async fn test_attach_pending_skips_expenses_with_receipt() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, MATCH_CSV)
            .await
            .unwrap();
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        import_receipt(&state, user_id, pdf).await.unwrap();

        sqlx::query(
            "INSERT INTO receipts (id, user_id, date, total, currency, account, fiscal_id)
             VALUES (?, ?, ?, ?, 'BYN', ?, ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(user_id.to_string())
        .bind(NaiveDate::from_ymd_opt(2026, 11, 2).unwrap())
        .bind("11.52")
        .bind("Payment card")
        .bind("000000000000000000000009")
        .execute(&state.pool)
        .await
        .unwrap();

        let extra_csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/3/2026,Payment card,Transport,-2,BYN,-2,BYN,Metro
";
        let report = expense_service::import_csv(&state, user_id, extra_csv)
            .await
            .unwrap();
        assert_eq!(report.receipts_attached, 0);
        assert_eq!(list_pending_receipts(&state, user_id).await.unwrap().len(), 1);
    }

    async fn attached_expense_amount(state: &AppState) -> String {
        sqlx::query_scalar("SELECT e.amount FROM expenses e JOIN receipts r ON r.expense_id = e.id")
            .fetch_one(&state.pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn test_import_receipt_attaches_within_tolerance() {
        let (state, user_id) = registered_state().await;
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-11.52,BYN,-11.52,BYN,Euroopt
";
        expense_service::import_csv(&state, user_id, csv)
            .await
            .unwrap();
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let report = import_receipt(&state, user_id, pdf).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Attached);
        assert!(list_pending_receipts(&state, user_id)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn test_exact_match_preferred_over_tolerance() {
        let (state, user_id) = registered_state().await;
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-11.52,BYN,-11.52,BYN,Rounded entry
11/2/2026,Payment card,Food,-11.51,BYN,-11.51,BYN,Euroopt
";
        expense_service::import_csv(&state, user_id, csv)
            .await
            .unwrap();
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let report = import_receipt(&state, user_id, pdf).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Attached);
        assert_eq!(attached_expense_amount(&state).await, "11.51");
    }

    #[tokio::test]
    async fn test_pending_exact_match_beats_earlier_tolerance_receipt() {
        let (state, user_id) = registered_state().await;
        import_receipt_text(&state, user_id, RECEIPT_TEXT)
            .await
            .unwrap();
        let exact = RECEIPT_TEXT
            .replace("000000000000000000000001", "000000000000000000000003")
            .replace("3.99", "3.89")
            .replace("11.51", "11.41");
        import_receipt_text(&state, user_id, &exact)
            .await
            .unwrap();
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-11.41,BYN,-11.41,BYN,Exact receipt
";
        let report = expense_service::import_csv(&state, user_id, csv)
            .await
            .unwrap();
        assert_eq!(report.receipts_attached, 1);
        assert_eq!(attached_expense_amount(&state).await, "11.41");
        let pending = list_pending_receipts(&state, user_id).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].total, dec!(11.51));
    }

    #[tokio::test]
    async fn test_closest_candidate_wins_over_earlier_row() {
        let (state, user_id) = registered_state().await;
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-12.40,BYN,-12.40,BYN,Rounded up
11/2/2026,Payment card,Food,-11.52,BYN,-11.52,BYN,Euroopt
";
        expense_service::import_csv(&state, user_id, csv)
            .await
            .unwrap();
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let report = import_receipt(&state, user_id, pdf).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Attached);
        assert_eq!(attached_expense_amount(&state).await, "11.52");
    }

    #[tokio::test]
    async fn test_delta_of_one_ruble_does_not_attach() {
        let (state, user_id) = registered_state().await;
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-12.51,BYN,-12.51,BYN,Euroopt
11/2/2026,Payment card,Food,-10.51,BYN,-10.51,BYN,Euroopt
";
        expense_service::import_csv(&state, user_id, csv)
            .await
            .unwrap();
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let report = import_receipt(&state, user_id, pdf).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Pending);
        assert_eq!(list_pending_receipts(&state, user_id).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn test_delete_expense_reverts_receipt_to_pending() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, MATCH_CSV)
            .await
            .unwrap();
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        let report = import_receipt(&state, user_id, pdf).await.unwrap();
        let expense_id = report.expense_id.unwrap();

        expense_service::delete_expense(&state, user_id, expense_id)
            .await
            .unwrap();
        assert_eq!(list_pending_receipts(&state, user_id).await.unwrap().len(), 1);

        let report = expense_service::import_csv(&state, user_id, MATCH_CSV)
            .await
            .unwrap();
        assert_eq!(report.receipts_attached, 1);
        assert!(list_pending_receipts(&state, user_id)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn test_import_receipt_rejects_non_pdf() {
        let (state, user_id) = registered_state().await;
        let err = import_receipt(&state, user_id, b"definitely not a pdf")
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)));
    }

    #[test]
    fn test_looks_like_image() {
        for image in [
            &b"\xFF\xD8\xFF\xE0\x00\x10JFIF"[..],
            &b"\x89PNG\r\n\x1A\n\x00\x00"[..],
            &b"RIFF\x24\x00\x00\x00WEBPVP8 "[..],
            &b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00"[..],
            &b"\x00\x00\x00\x18ftypmif1\x00\x00\x00\x00"[..],
        ] {
            assert!(looks_like_image(image), "{image:?}");
        }
        for other in [
            &b"%PDF-1.7"[..],
            &b"<!DOCTYPE html>"[..],
            &b"\xEF\xBB\xBFdate,account,category"[..],
            &b"GIF89a"[..],
            &b"RIFF\x24\x00\x00\x00WAVE"[..],
            &b"RIFF"[..],
            &b"\x00\x00\x00\x18ftypisom"[..],
            &b""[..],
        ] {
            assert!(!looks_like_image(other), "{other:?}");
        }
    }

    #[test]
    fn test_run_text_extractor_missing_program_is_internal() {
        let program = "/nonexistent/detally-ocr";
        let err = run_text_extractor(program, &[], b"image").unwrap_err();
        let AppError::Internal(msg) = err else {
            panic!("expected Internal, got {err:?}");
        };
        assert!(msg.contains(&format!("cannot spawn {program}")));
    }

    #[test]
    fn test_run_text_extractor_failed_exit_is_bad_request() {
        let script = temp_script(
            "failing_ocr",
            "cat > /dev/null\necho 'cannot decode image' >&2\nexit 2",
        );
        let err = run_text_extractor(script.to_str().unwrap(), &[], b"image").unwrap_err();
        std::fs::remove_file(script).unwrap();
        assert!(
            matches!(err, AppError::BadRequest(ref msg) if msg.contains("cannot decode image")),
            "{err:?}"
        );
    }

    const EQUALS_RECEIPT_TEXT: &str = r#"ООО "ТЕСТЦЕНТР"
УНП 100000010
Платежный документ N док. 01234567
Набор кнопок
=2,35 *1.000 =2,35
Коврик для мыши
=4,10 *1.000 =4,10
Кабель USB
=1,25 *1.000 =1,25
ИТОГО К ОПЛАТЕ: 7.70
Оплачено 7.70
09.03.2026 10:12:45
УИ 0000000000000000000000C1
"#;

    const CURRENCY_CODE_RECEIPT_TEXT: &str = r#"Банк Тест 03.07.2024
12:15:09
ООО "ТЕСТУПАК"
УНП: 100000012
Рег. N: 100000013
Платёжный документ
N док. 41
Кассир: КАССИР 2
Коробка картонная
12,40 x 1,000 12,40 BYN
К оплате: 12,40 BYN
Наличные: 12,40 BYN
УИ: 0000000000000000000000C2
"#;

    #[test]
    fn test_parse_receipt_amounts_with_equals_sign() {
        let receipt = parse_receipt(EQUALS_RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.items.len(), 3);
        let names: Vec<&str> = receipt.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["Набор кнопок", "Коврик для мыши", "Кабель USB"]);
        assert_eq!(receipt.items[1].unit_price, dec!(4.10));
        assert_eq!(receipt.items[1].quantity, dec!(1.000));
        assert_eq!(receipt.items[1].total, dec!(4.10));
        assert_eq!(receipt.total, dec!(7.70));
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 3, 9).unwrap());
        assert_eq!(receipt.account, Account::Cash);
        assert_eq!(receipt.fiscal_id, "0000000000000000000000C1");
    }

    #[test]
    fn test_parse_receipt_currency_code_after_amounts() {
        assert_eq!(
            split_price_tail("12,40 x 1,000 12,40 BYN"),
            Some((String::new(), dec!(12.40), dec!(1.000), dec!(12.40)))
        );
        assert_eq!(total_label("К оплате: 12,40 BYN"), Some("к оплате"));
        assert_eq!(total_label("К ОПЛАТЕ"), Some("к оплате"));

        let receipt = parse_receipt(CURRENCY_CODE_RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].name, "Коробка картонная");
        assert_eq!(receipt.items[0].total, dec!(12.40));
        assert_eq!(receipt.total, dec!(12.40));
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2024, 7, 3).unwrap());
        assert_eq!(receipt.account, Account::Cash);
        assert_eq!(receipt.fiscal_id, "0000000000000000000000C2");
    }

    const GLUED_RECEIPT_TEXT: &str = r#"ООО "ТЕСТАПТЕКА"
Платежный документ
Банковский чек N 1
Набор марок          36.10x1.000 =36.10
Конверты             14.05x1.000 =14.05
Итого                                50.15
ИТОГО К ОПЛАТЕ (BYN):                50.15
Безналичными:                        50.15
Кассир: Иванова Анна Петровна
22.05.2024 09:41
УИ 0000000000000000000000C3
"#;

    const NO_UNIT_PRICE_RECEIPT_TEXT: &str = r#"ООО "ТЕСТКИОСК"
Платежный документ
N док. 17
Вода газированная 0,5 л
4810000000000 х1.000 2.20
ИТОГО 2.20
ИТОГО К ОПЛАТЕ 2.20
БАНК.КАРТА 2.20
Кассир Киоск 16.06.2025 09:12:40
УИ 0000000000000000000000C4
"#;

    #[test]
    fn test_parse_receipt_glued_multiplier() {
        assert_eq!(
            split_price_tail("36.10x1.000 =36.10"),
            Some((String::new(), dec!(36.10), dec!(1.000), dec!(36.10)))
        );
        // a pack size in a name has no kopecks and keeps its token
        assert_eq!(
            split_price_tail("БУМАГА 1*8РУЛ 3.50 1шт 3,50"),
            Some((
                "БУМАГА 1*8РУЛ".to_string(),
                dec!(3.50),
                dec!(1),
                dec!(3.50)
            ))
        );
        assert_eq!(
            split_price_tail("БУМАГА 3-Х СЛ.1*8РУЛ 3.50 1шт 3,50"),
            Some((
                "БУМАГА 3-Х СЛ.1*8РУЛ".to_string(),
                dec!(3.50),
                dec!(1),
                dec!(3.50)
            ))
        );

        let receipt = parse_receipt(GLUED_RECEIPT_TEXT).unwrap();
        let names: Vec<&str> = receipt.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["Набор марок", "Конверты"]);
        assert_eq!(receipt.items[1].unit_price, dec!(14.05));
        assert_eq!(receipt.items[1].quantity, dec!(1.000));
        assert_eq!(receipt.total, dec!(50.15));
        assert_eq!(receipt.account, Account::PaymentCard);
    }

    #[test]
    fn test_parse_quantity_ocr_multiplier() {
        assert_eq!(parse_quantity("ж1.000"), Some(dec!(1.000)));
        assert_eq!(parse_quantity("Ж2"), Some(dec!(2)));
    }

    #[test]
    fn test_split_price_tail_quantity_first() {
        assert_eq!(
            split_price_tail("3 * 2.15 6.45"),
            Some((String::new(), dec!(2.15), dec!(3), dec!(6.45)))
        );
        assert_eq!(
            split_price_tail("1.500 × 4.20 6.30"),
            Some((String::new(), dec!(4.20), dec!(1.500), dec!(6.30)))
        );
        // neither operand carries kopecks: the first stays the price
        assert_eq!(
            split_price_tail("5 x2 10"),
            Some((String::new(), dec!(5), dec!(2), dec!(10)))
        );
    }

    #[test]
    fn test_parse_receipt_item_line_without_unit_price() {
        assert_eq!(
            split_price_tail("4810000000000 х0.500 1.50"),
            Some((
                "4810000000000".to_string(),
                dec!(3.00),
                dec!(0.500),
                dec!(1.50)
            ))
        );
        assert_eq!(split_price_tail("Вода х0 1.50"), None);
        // a quotient that does not terminate is rounded to kopecks
        assert_eq!(
            split_price_tail("4810000000000 х3.000 1.00"),
            Some((
                "4810000000000".to_string(),
                dec!(0.33),
                dec!(3.000),
                dec!(1.00)
            ))
        );
        // a quotient that does not fit is no unit price
        assert_eq!(
            split_price_tail("4810000000000 х0.0000000000000000000000000001 79228162514264337593543950335"),
            None
        );

        let receipt = parse_receipt(NO_UNIT_PRICE_RECEIPT_TEXT).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].code, "4810000000000");
        assert_eq!(receipt.items[0].name, "Вода газированная 0,5 л");
        assert_eq!(receipt.items[0].unit_price, dec!(2.20));
        assert_eq!(receipt.items[0].quantity, dec!(1.000));
        assert_eq!(receipt.total, dec!(2.20));
    }

    #[test]
    fn test_parse_quantity_unit_before_multiplier() {
        assert_eq!(parse_quantity("шт×1.000"), Some(dec!(1.000)));
        assert_eq!(parse_quantity("кг*0.742"), Some(dec!(0.742)));
    }

    const WRAPPED_CODED_RECEIPT_TEXT: &str = r#"ООО "ТЕСТТОРГ"
Платежный документ
N док. 00006
1000001
Круассан сливочный с
шоколадной начинкой, 90 г
2.50            х 1.000            2.50
1000002
Вода минеральная
газированная 1,5 л
1.20            х 2.000            2.40
ИТОГО К ОПЛАТЕ                                                            4.90
02-11-2026 18:34
УИ: 0000000000000000000000C5
"#;

    #[test]
    fn test_parse_receipt_name_wraps_between_code_and_price() {
        let receipt = parse_receipt(WRAPPED_CODED_RECEIPT_TEXT).unwrap();
        let codes: Vec<&str> = receipt.items.iter().map(|i| i.code.as_str()).collect();
        assert_eq!(codes, vec!["1000001", "1000002"]);
        let names: Vec<&str> = receipt.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Круассан сливочный с шоколадной начинкой, 90 г",
                "Вода минеральная газированная 1,5 л",
            ]
        );
        assert_eq!(receipt.items[1].quantity, dec!(2.000));
        assert_eq!(receipt.total, dec!(4.90));
    }

    #[test]
    fn test_parse_receipt_number_block_without_price_is_dropped() {
        // a register number on a line of its own opens a block that never gets a price;
        // the receipt adds up without it, so it is junk and is dropped
        let junk_at_boundary = "ООО \"ТЕСТМАРКЕТ\"\n0000123\nПлатежный документ N док. 00007\n1000001\nЯблоко РБ 1кг\n1.16 х 1.072 1.24\nИТОГО К ОПЛАТЕ 1.24\n02-11-2026 18:34\nУИ: 0000000000000000000000B5\n";
        let receipt = parse_receipt(junk_at_boundary).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].name, "Яблоко РБ 1кг");
        assert_eq!(receipt.total, dec!(1.24));

        // more than three lines without a price make a block junk as well
        let long_junk = "ООО \"ТЕСТТЕРМИНАЛ\"\n000\nКАРТ-ЧЕК: 7/11\nДЛЯ КЛИЕНТА\n03.05.2025 10:08\nКОД: 00\nAID: A0000000041010\n1000001\nЯблоко РБ 1кг\n1.16 х 1.072 1.24\nИТОГО К ОПЛАТЕ 1.24\n02-11-2026 18:34\nУИ: 0000000000000000000000B5\n";
        let receipt = parse_receipt(long_junk).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].name, "Яблоко РБ 1кг");
        assert_eq!(receipt.total, dec!(1.24));
    }

    #[test]
    fn test_parse_receipt_unpriced_block_names_item_when_sum_differs() {
        // the item's price line is unreadable: the error names the item and its lines
        let text = map_line_containing(RECEIPT_TEXT, "х1", |l| l.replacen("х1", "z1", 1));
        let err = parse_receipt(&text).unwrap_err().to_string();
        assert!(
            err.contains(
                "cannot parse price line for item 'Риет-салат \"САМОЕ ВРЕМЯ\"(ветч/сыр)140г 2.99 z1 2.99'"
            ),
            "{err}"
        );
    }

    #[test]
    fn test_parse_receipt_single_unpriced_item_names_item() {
        let text = "ООО \"ТЕСТМАРКЕТ\"\n1000001\nГруша конференция 1кг\n2.10 z1 2.10\nИТОГО К ОПЛАТЕ 2.10\n05.12.2026 10:15\nУИ 0000000000000000000000B5\n";
        let err = parse_receipt(text).unwrap_err().to_string();
        assert!(
            err.contains("cannot parse price line for item 'Груша конференция 1кг 2.10 z1 2.10'"),
            "{err}"
        );
    }

    #[test]
    fn test_parse_receipt_number_line_before_item_with_own_code() {
        let text = "ООО \"ТЕСТМАРКЕТ\"\n0000123\n1002345 Яблоки сетка 2кг 3.20 *0.847 2,71\nИТОГО К ОПЛАТЕ 2.71\n05.12.2026 10:15\nУИ 0000000000000000000000B5\n";
        let receipt = parse_receipt(text).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].code, "1002345");
        assert_eq!(receipt.items[0].name, "Яблоки сетка 2кг");
        assert_eq!(receipt.total, dec!(2.71));
    }

    #[test]
    fn test_parse_receipt_number_line_before_inline_item_without_code() {
        // the item line carries a name of its own but no code: the digit line is dropped
        // just the same, and the register number is not read as the item's code
        let text = "ООО \"ТЕСТМАРКЕТ\"\n0000123\nГруши свежие 3.10 *1.000 3.10\nИТОГО К ОПЛАТЕ 3.10\n05.12.2026 10:15\nУИ 0000000000000000000000B5\n";
        let receipt = parse_receipt(text).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].code, "");
        assert_eq!(receipt.items[0].name, "Груши свежие");
        assert_eq!(receipt.items[0].total, dec!(3.10));
    }

    #[test]
    fn test_parse_receipt_unit_line_after_item_stays_out_of_next_name() {
        let text = "1000001 Томат вес 1кг 3.10 *0.500 1.55\n1кг\n1000002 Капуста вес 2.10 *1.000 2.10\nИТОГО К ОПЛАТЕ 3.65\n05.12.2026 10:15\nУИ 0000000000000000000000B5\n";
        let receipt = parse_receipt(text).unwrap();
        let names: Vec<&str> = receipt.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["Томат вес 1кг", "Капуста вес"]);
        assert_eq!(receipt.total, dec!(3.65));
    }

    #[test]
    fn test_parse_receipt_discount_with_long_label() {
        assert_eq!(parse_discount_line("СКИДКА НА СУММУ =0.15-"), Some(dec!(-0.15)));
        assert_eq!(parse_discount_line("Скидка по карте 0.45"), Some(dec!(-0.45)));
        // an item whose name starts with the word is no discount
        assert_eq!(parse_discount_line("Скидка дня 1.50 *1.000 1.50"), None);

        let text = "Губка для посуды\n=0.90 *1.000 =0.90\nСКИДКА НА СУММУ =0.15-\nИТОГО К ОПЛАТЕ =0.75\n05.12.2026 10:15\nУИ 0000000000000000000000C6\n";
        let receipt = parse_receipt(text).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].discount, dec!(-0.15));
        assert_eq!(receipt.items[0].total, dec!(0.75));

        let text = "Хлеб\n2.00 *1.000 2.00\nСкидка дня 1.50 *1.000 1.50\nИТОГО К ОПЛАТЕ 3.50\n05.12.2026 10:15\nУИ 0000000000000000000000C6\n";
        let receipt = parse_receipt(text).unwrap();
        assert_eq!(receipt.items.len(), 2);
        assert!(receipt.items.iter().all(|i| i.discount == Decimal::ZERO));
        assert_eq!(receipt.total, dec!(3.50));
    }

    #[test]
    fn test_parse_receipt_discount_at_bottom() {
        let text = "Хлеб\n2.00 *1.000 2.00\nСыр\n5.00 *1.000 5.00\nИТОГО\nСКИДКА ПО КАРТЕ -1.05\nИТОГО К ОПЛАТЕ 5.95\n15.09.2026 22:07\nУИ 0000000000000000000000C7\n";
        let receipt = parse_receipt(text).unwrap();
        assert_eq!(receipt.items.len(), 2);
        assert_eq!(receipt.items[0].discount, Decimal::ZERO);
        assert_eq!(receipt.items[1].discount, dec!(-1.05));
        assert_eq!(receipt.items[1].total, dec!(3.95));
        assert_eq!(receipt.total, dec!(5.95));

        // a bottom discount that does not add up changes nothing and is an error
        let err = parse_receipt(&text.replace("ИТОГО К ОПЛАТЕ 5.95", "ИТОГО К ОПЛАТЕ 6.00"))
            .unwrap_err();
        assert!(err.to_string().contains("total mismatch"), "{err}");
    }

    #[test]
    fn test_parse_receipt_bottom_discount_beyond_the_decimal_range_is_refused() {
        for text in [
            "Сливки\n50000000000000000000000000000 *1.000 50000000000000000000000000000\nИТОГО\nСКИДКА НА ЧЕК -50000000000000000000000000000\nИТОГО К ОПЛАТЕ 1.00\n15.09.2026 22:07\nУИ 0000000000000000000000C7\n",
            "Сливки\n25000000000000000000000000000 *1.000 25000000000000000000000000000\nСметана\n25000000000000000000000000000 *1.000 25000000000000000000000000000\nВозврат\n-70000000000000000000000000000 *1.000 -70000000000000000000000000000\nИТОГО\nСКИДКА НА ЧЕК -30000000000000000000000000000\nИТОГО К ОПЛАТЕ -50000000000000000000000000000\n15.09.2026 22:07\nУИ 0000000000000000000000C7\n",
        ] {
            let err = parse_receipt(text).unwrap_err();
            assert!(
                matches!(err, AppError::BadRequest(ref msg) if msg.contains("total mismatch")),
                "{err}"
            );
        }
    }

    #[test]
    fn test_parse_receipt_card_word_in_item_name_stays_cash() {
        // a single item carries the receipt total on its own line, so a card word in its
        // name is no payment by card
        let text = "Картофель розовый 2.04 х 0.815 1.66\nИТОГО К ОПЛАТЕ 1.66\nНАЛИЧНЫМИ 1.66\n05.12.2026 10:15\nУИ 0000000000000000000000B5\n";
        let receipt = parse_receipt(text).unwrap();
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].name, "Картофель розовый");
        assert_eq!(receipt.total, dec!(1.66));
        assert_eq!(receipt.account, Account::Cash);
    }

    #[test]
    fn test_parse_receipt_cashless_word_without_amount() {
        // the cashless word alone names the payment form; only a zero sum right after it
        // says that nothing was paid that way
        let account = |payment: &str| {
            parse_receipt(&SLIP_RECEIPT_TEXT.replace("Наличными 20.00\nСдача 9,40", payment))
                .unwrap()
                .account
        };
        assert_eq!(account("БЕЗНАЛИЧНЫМИ"), Account::PaymentCard);
        assert_eq!(account("Безналичными: 10.60 Сдача 0.00"), Account::PaymentCard);
        assert_eq!(account("Наличными 10.60 Безналичными: 0.00"), Account::Cash);
    }

    #[test]
    fn test_parse_receipt_card_payment_wordings() {
        let cashless = SLIP_RECEIPT_TEXT.replace("Наличными 20.00\nСдача 9,40", "Безналичными: 10.60");
        assert_eq!(
            parse_receipt(&cashless).unwrap().account,
            Account::PaymentCard
        );

        let card_word = SLIP_RECEIPT_TEXT.replace("Наличными 20.00\nСдача 9,40", "банковская карта 10.60");
        assert_eq!(
            parse_receipt(&card_word).unwrap().account,
            Account::PaymentCard
        );

        // a card word without the paid sum, and a cashless line with nothing paid, stay cash
        let loyalty = SLIP_RECEIPT_TEXT.replace("Наличными 20.00", "Бонусная карта: 752");
        assert_eq!(parse_receipt(&loyalty).unwrap().account, Account::Cash);
        let nothing_paid = SLIP_RECEIPT_TEXT.replace("Наличными 20.00", "Безналичными: 0.00");
        assert_eq!(
            parse_receipt(&nothing_paid).unwrap().account,
            Account::Cash
        );
    }

    #[tokio::test]
    #[ignore = "needs the built detally-ocr engine (macOS)"]
    async fn live_ocr_photo_fixture_parses_and_imports() {
        let image = include_bytes!("../../../tests/fixtures/check_photo.png");
        let text = extract_image_text(image).unwrap();
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.items.len(), 4);
        let sum: Decimal = receipt.items.iter().map(|i| i.total).sum();
        assert_eq!(sum, dec!(11.51));
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 11, 2).unwrap());
        assert_eq!(receipt.account, Account::PaymentCard);
        assert_eq!(receipt.fiscal_id, "0000000000000000000000A1");

        let (state, user_id) = registered_state().await;
        let report = import_receipt_text(&state, user_id, &text).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Pending);
        assert_eq!(report.item_count, 4);
    }

    #[tokio::test]
    #[ignore = "needs the built detally-ocr engine (macOS)"]
    async fn live_ocr_photo_fixture_rotated_imports() {
        let image = include_bytes!("../../../tests/fixtures/check_photo_rotated.jpg");
        let text = extract_image_text(image).unwrap();
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.items.len(), 4);
        assert_eq!(receipt.total, dec!(11.51));
        assert_eq!(receipt.fiscal_id, "0000000000000000000000A1");

        let (state, user_id) = registered_state().await;
        let report = import_receipt_text(&state, user_id, &text).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Pending);
        assert_eq!(report.item_count, 4);
    }

    #[tokio::test]
    #[ignore = "needs the built detally-ocr engine (macOS)"]
    async fn live_ocr_multiline_photo_parses_and_imports() {
        let image = include_bytes!("../../../tests/fixtures/multiline_photo.png");
        let text = extract_image_text(image).unwrap();
        assert_eq!(text.lines().last(), Some("QR 0000000000000000000000A5"));
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.items.len(), 2);
        assert_eq!(receipt.items[0].code, "4620000000001");
        assert!(receipt.items[0]
            .name
            .starts_with("Паста зубная мятная, отбеливающая,"));
        assert!(receipt.items[0].name.ends_with("75 мл"));
        assert_eq!(receipt.items[0].total, dec!(2.70));
        assert_eq!(receipt.items[1].quantity, dec!(2.000));
        let sum: Decimal = receipt.items.iter().map(|i| i.total).sum();
        assert_eq!(sum, dec!(17.10));
        assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 12, 5).unwrap());
        assert_eq!(receipt.account, Account::PaymentCard);
        assert_eq!(receipt.fiscal_id, "0000000000000000000000A5");

        let (state, user_id) = registered_state().await;
        let report = import_receipt_text(&state, user_id, &text).await.unwrap();
        assert_eq!(report.status, ReceiptStatus::Pending);
        assert_eq!(report.item_count, 2);
    }

    #[test]
    #[ignore = "needs the built detally-ocr engine (macOS)"]
    fn live_ocr_blank_image_is_bad_request() {
        let blank = include_bytes!("../../../tests/fixtures/blank.png");
        let err = extract_image_text(blank).unwrap_err();
        assert!(
            matches!(err, AppError::BadRequest(ref msg) if msg.contains("no text recognized")),
            "{err:?}"
        );
    }

    #[test]
    #[ignore = "needs the built detally-ocr engine (macOS)"]
    fn live_ocr_corrupt_image_is_bad_request() {
        let err = extract_image_text(b"\xFF\xD8\xFF\xE0 not a jpeg").unwrap_err();
        assert!(
            matches!(err, AppError::BadRequest(ref msg) if msg.contains("cannot decode image")),
            "{err:?}"
        );
    }

    // a non-fiscal slip: the paper carries neither УИ nor a QR code
    const EXPECTED_REFUSALS: [&str; 1] = ["check8.HEIC"];

    // public samples the parser must keep refusing: OCR lost a row or a digit that no
    // store-neutral rule may repair, or the receipt is of another country
    const KNOWN_REFUSALS: [&str; 10] = [
        "check11.jpg",
        "check13.jpg",
        "check14.jpeg",
        "check15.jpg",
        "check17.jpg",
        "check18.png",
        "content_almi.jpg",
        "content_feroniya.jpg",
        "content_grin.jpg",
        "content_santa.jpg",
    ];

    #[test]
    #[ignore = "needs the built detally-ocr engine (macOS) and the gitignored real photos"]
    fn live_ocr_real_photos_parse() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut photos: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file() && path.file_name().is_some_and(is_real_photo_name))
            .collect();
        photos.sort();
        let mut failures = Vec::new();
        for path in photos {
            let bytes = std::fs::read(&path).unwrap();
            if !looks_like_image(&bytes) {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy();
            let refusal_expected = EXPECTED_REFUSALS.contains(&name.as_ref());
            let known_refusal = KNOWN_REFUSALS.contains(&name.as_ref());
            let parsed = extract_image_text(&bytes)
                .map_err(|e| e.to_string())
                .and_then(|text| {
                    parse_receipt(&text).map_err(|e| format!("{e}\n{}", numbered_lines(&text)))
                });
            match parsed {
                Ok(receipt) if refusal_expected || known_refusal => failures.push(format!(
                    "{name}: expected a refusal, parsed {} items with total {}",
                    receipt.items.len(),
                    receipt.total
                )),
                Ok(receipt) => println!(
                    "{name}: {} items, total {}, date {}, id {}",
                    receipt.items.len(),
                    receipt.total,
                    receipt.date,
                    receipt.fiscal_id
                ),
                Err(reason) if refusal_expected && reason.contains("no unique id") => println!(
                    "{name}: refused as expected ({})",
                    reason.lines().next().unwrap_or_default()
                ),
                Err(reason) if known_refusal => println!(
                    "{name}: refused as expected ({})",
                    reason.lines().next().unwrap_or_default()
                ),
                Err(reason) => failures.push(format!("{name}: {reason}")),
            }
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    fn numbered_lines(text: &str) -> String {
        text.lines()
            .enumerate()
            .map(|(i, line)| format!("{:>3}: {line}", i + 1))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn is_real_photo_name(name: &OsStr) -> bool {
        let Some(name) = name.to_str() else {
            return false;
        };
        name.strip_prefix("check")
            .and_then(|rest| rest.split('.').next())
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            || name.starts_with("content_")
    }
}
