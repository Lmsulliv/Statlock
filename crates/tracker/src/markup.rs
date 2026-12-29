//! Asset-description markup to plain text.
//!
//! The assets API writes item text as HTML fragments (highlight spans, line breaks,
//! inline SVG icons). This is the ONLY place that markup is handled: text is cleaned
//! once, on load, so nothing downstream ever holds HTML. Keeping only the text is safer
//! than an allow-list of tags, because a tag nobody thought of is dropped too.

/// Elements whose contents are not prose.
const SKIPPED_ELEMENTS: [&str; 3] = ["svg", "script", "style"];
/// Elements whose contents are not markup either, so a "<" inside them opens no tag.
const RAW_TEXT_ELEMENTS: [&str; 2] = ["script", "style"];

/// The readable text of an HTML fragment, or None when there is none.
pub fn to_plain_text(markup: Option<&str>) -> Option<String> {
    let mut text = TextExtractor::default();
    let mut rest = markup?;
    while !rest.is_empty() {
        let (token, length) = next_token(rest);
        rest = &rest[length..];
        if let Token::Start(tag) = &token
            && RAW_TEXT_ELEMENTS.contains(&tag.name.as_str())
            && !tag.self_closing
        {
            rest = skip_raw_text(rest, &tag.name);
        }
        text.handle(token);
    }
    text.finish()
}

// ── Text assembly ────────────────────────────────────────────────────────────

#[derive(Default)]
struct TextExtractor {
    out: String,
    skip_depth: usize,
    /// An icon's alt text, held back until we see whether a label repeats it.
    pending_alt: Option<String>,
}

impl TextExtractor {
    fn handle(&mut self, token: Token) {
        match token {
            Token::Start(tag) => self.start_tag(tag),
            Token::End(name) if is_skipped(&name) => self.skip_depth = self.skip_depth.saturating_sub(1),
            Token::Text(text) if self.skip_depth == 0 => self.text(&text),
            _ => {}
        }
    }

    fn start_tag(&mut self, tag: StartTag) {
        if is_skipped(&tag.name) {
            self.skip_depth += usize::from(!tag.self_closing);
        } else if tag.name == "br" {
            self.flush_alt();
            self.out.push('\n');
        } else if tag.name == "img" {
            self.flush_alt();
            self.pending_alt = tag.alt.filter(|alt| !alt.is_empty());
        }
    }

    fn text(&mut self, text: &str) {
        let words = text.trim();
        if !words.is_empty() {
            // An icon is normally followed by a label with the same words.
            let repeated = |alt: &mut String| words.to_lowercase().starts_with(&alt.to_lowercase());
            self.pending_alt.take_if(repeated);
            self.flush_alt();
        }
        // Only <br> breaks a line; newlines in the source are just wrapping.
        self.out.extend(text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }));
    }

    fn flush_alt(&mut self) {
        if let Some(alt) = self.pending_alt.take() {
            self.out.push_str(&alt);
        }
    }

    fn finish(mut self) -> Option<String> {
        self.flush_alt();
        let lines: Vec<String> = self.out.split('\n').map(collapse_spaces).collect();
        let text = lines.join("\n").trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}

fn is_skipped(name: &str) -> bool {
    SKIPPED_ELEMENTS.contains(&name)
}

fn collapse_spaces(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ── Tokenizer ────────────────────────────────────────────────────────────────

struct StartTag {
    /// Lower case.
    name: String,
    /// The one attribute with readable text in it.
    alt: Option<String>,
    self_closing: bool,
}

enum Token {
    Start(StartTag),
    End(String),
    Text(String),
    /// A comment, a declaration or a processing instruction.
    Ignored,
}

/// The first token of a non-empty `rest`, and its length in bytes.
fn next_token(rest: &str) -> (Token, usize) {
    if !rest.starts_with('<') {
        let end = rest.find('<').unwrap_or(rest.len());
        return (Token::Text(unescape(&rest[..end])), end);
    }
    let opens_name = |s: &str| s.starts_with(|c: char| c.is_ascii_alphabetic());
    let through = |close: &str| rest.find(close).map(|at| at + close.len());
    let token = if opens_name(&rest[1..]) {
        start_tag(rest)
    } else if rest.starts_with("</") && opens_name(&rest[2..]) {
        through(">").map(|end| (Token::End(tag_name(&rest[2..end]).to_ascii_lowercase()), end))
    } else if rest.starts_with("<!--") {
        through("-->").map(|end| (Token::Ignored, end))
    } else if rest.starts_with("</") || rest.starts_with("<!") || rest.starts_with("<?") {
        through(">").map(|end| (Token::Ignored, end))
    } else {
        Some((Token::Text("<".to_string()), 1)) // a plain "less than"
    };
    token.unwrap_or_else(|| unfinished(rest))
}

/// Markup that never ends is shown as written, up to the next place a tag can start.
fn unfinished(rest: &str) -> (Token, usize) {
    let end = rest.find('>').map(|at| at + 1).or_else(|| rest[1..].find('<').map(|at| at + 1)).unwrap_or(rest.len());
    (Token::Text(unescape(&rest[..end])), end)
}

fn tag_name(after_bracket: &str) -> &str {
    let end = after_bracket.find(|c: char| c.is_whitespace() || c == '/' || c == '>');
    &after_bracket[..end.unwrap_or(after_bracket.len())]
}

/// Read a start tag. None when it has no end, or a quote in it is never closed.
fn start_tag(rest: &str) -> Option<(Token, usize)> {
    let name = tag_name(&rest[1..]);
    let mut tag = StartTag { name: name.to_ascii_lowercase(), alt: None, self_closing: false };
    let mut at = 1 + name.len();
    loop {
        let gap = rest[at..].find(|c: char| !c.is_whitespace() && c != '/')?;
        tag.self_closing = rest[at..at + gap].ends_with('/');
        at += gap;
        if rest[at..].starts_with('>') {
            return Some((Token::Start(tag), at + 1));
        }
        let (name, value, length) = attribute(&rest[at..])?;
        if name.eq_ignore_ascii_case("alt") {
            tag.alt = value.map(unescape);
        }
        at += length;
    }
}

/// The attribute at the start of `rest`: its name, its value and its length in bytes.
fn attribute(rest: &str) -> Option<(&str, Option<&str>, usize)> {
    // The first character always belongs to the name, so every call moves forward.
    let first = rest.chars().next()?.len_utf8();
    let name_end = first + rest[first..].find(|c: char| c.is_whitespace() || matches!(c, '/' | '>' | '='))?;
    let name = &rest[..name_end];
    let Some(value) = rest[name_end..].trim_start().strip_prefix('=').map(str::trim_start) else {
        return Some((name, None, name_end));
    };
    let start = rest.len() - value.len();
    if let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let length = value[1..].find(quote)?;
        return Some((name, Some(&value[1..1 + length]), start + length + 2));
    }
    let length = value.find(|c: char| c.is_whitespace() || c == '>')?;
    Some((name, Some(&value[..length]), start + length))
}

/// What follows the contents of a script or style element, from its end tag on.
fn skip_raw_text<'a>(rest: &'a str, name: &str) -> &'a str {
    let ends_here =
        |at: &usize| rest.get(at + 2..at + 2 + name.len()).is_some_and(|found| found.eq_ignore_ascii_case(name));
    let end = rest.match_indices("</").map(|(at, _)| at).find(ends_here);
    &rest[end.unwrap_or(rest.len())..]
}

// ── Character references ─────────────────────────────────────────────────────

/// The named references game text realistically uses. The first group may also be
/// written without its semicolon.
const NAMES_WITHOUT_SEMICOLON: [(&str, &str); 19] = [
    ("amp", "&"),
    ("lt", "<"),
    ("gt", ">"),
    ("quot", "\""),
    ("nbsp", "\u{a0}"),
    ("copy", "©"),
    ("reg", "®"),
    ("deg", "°"),
    ("plusmn", "±"),
    ("times", "×"),
    ("divide", "÷"),
    ("middot", "·"),
    ("laquo", "«"),
    ("raquo", "»"),
    ("frac12", "½"),
    ("frac14", "¼"),
    ("frac34", "¾"),
    ("sup2", "²"),
    ("eacute", "é"),
];
const NAMES_WITH_SEMICOLON: [(&str, &str); 18] = [
    ("apos", "'"),
    ("ndash", "–"),
    ("mdash", "—"),
    ("hellip", "…"),
    ("lsquo", "‘"),
    ("rsquo", "’"),
    ("ldquo", "“"),
    ("rdquo", "”"),
    ("bull", "•"),
    ("trade", "™"),
    ("minus", "−"),
    ("infin", "∞"),
    ("le", "≤"),
    ("ge", "≥"),
    ("ne", "≠"),
    ("larr", "←"),
    ("rarr", "→"),
    ("thinsp", "\u{2009}"),
];

/// Replace character references. An unknown one is left as it is.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let (replacement, length) = character_reference(rest).unwrap_or(("&".to_string(), 1));
        out.push_str(&replacement);
        rest = &rest[length..];
    }
    out + rest
}

/// The reference at the start of `rest`, which begins with "&", and its length.
fn character_reference(rest: &str) -> Option<(String, usize)> {
    let body = &rest[1..];
    if let Some(number) = body.strip_prefix('#') {
        return numeric_reference(number).map(|(c, length)| (c.to_string(), 2 + length));
    }
    let name_end = body.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(body.len());
    let name = &body[..name_end];
    if body[name_end..].starts_with(';') {
        let known = NAMES_WITHOUT_SEMICOLON.iter().chain(&NAMES_WITH_SEMICOLON).find(|(known, _)| *known == name);
        if let Some((_, value)) = known {
            return Some((value.to_string(), 1 + name_end + 1));
        }
    }
    let (known, value) = NAMES_WITHOUT_SEMICOLON.iter().find(|(known, _)| name.starts_with(known))?;
    Some((value.to_string(), 1 + known.len()))
}

/// The character of "39;" or "x27;" and the length read. The semicolon is optional.
fn numeric_reference(number: &str) -> Option<(char, usize)> {
    let (digits, radix) = match number.strip_prefix(['x', 'X']) {
        Some(hex) => (hex, 16),
        None => (number, 10),
    };
    let count = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    if count == 0 {
        return None;
    }
    let semicolon = usize::from(digits[count..].starts_with(';'));
    // Too large, a surrogate or 0: no such character.
    let code = u32::from_str_radix(&digits[..count], radix).ok().filter(|code| *code != 0);
    let character = code.and_then(char::from_u32).unwrap_or(char::REPLACEMENT_CHARACTER);
    Some((windows_character(character), number.len() - digits.len() + count + semicolon))
}

/// References 128 to 159 mean the Windows-1252 characters, not the control codes that
/// have those numbers. Only the punctuation is worth mapping.
fn windows_character(c: char) -> char {
    match c {
        '\u{80}' => '€',
        '\u{85}' => '…',
        '\u{91}' => '‘',
        '\u{92}' => '’',
        '\u{93}' => '“',
        '\u{94}' => '”',
        '\u{95}' => '•',
        '\u{96}' => '–',
        '\u{97}' => '—',
        '\u{99}' => '™',
        other => other,
    }
}
