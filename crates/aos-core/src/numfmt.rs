//! Excel number formats: "0.00", "#,##0", "m/d/yyyy", "[Red]-0.0;0.0" and the
//! rest of the language, turning a value into the text a cell shows.
//!
//! A format has up to four sections separated by semicolons: positive,
//! negative, zero and text, or two sections with conditions like `[>100]`.
//! Each section is parsed once into tokens and cached, because the grid formats
//! every visible cell on every frame.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::date;
use crate::style::Rgb;
use crate::value::{Value, round15};

/// A value as shown, with the colour a `[Red]`-style section asked for.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Formatted {
    pub text: String,
    pub color: Option<Rgb>,
}

/// The formats offered by name in the ribbon's number format box.
pub const PRESETS: &[(&str, &str)] = &[
    ("General", "General"),
    ("Number", "0.00"),
    ("Currency", "$#,##0.00"),
    ("Accounting", r#"_("$"* #,##0.00_);_("$"* \(#,##0.00\);_("$"* "-"??_);_(@_)"#),
    ("Short Date", "m/d/yyyy"),
    ("Long Date", "dddd, mmmm d, yyyy"),
    ("Time", "h:mm:ss AM/PM"),
    ("Percentage", "0.00%"),
    ("Fraction", "# ?/?"),
    ("Scientific", "0.00E+00"),
    ("Text", "@"),
];

/// The format codes behind Excel's built-in numFmtId values, as an en-US
/// Excel shows them. Files only store a custom code for ids from 164 up.
pub fn builtin(id: u32) -> Option<&'static str> {
    Some(match id {
        0 => "General",
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "$#,##0_);($#,##0)",
        6 => "$#,##0_);[Red]($#,##0)",
        7 => "$#,##0.00_);($#,##0.00)",
        8 => "$#,##0.00_);[Red]($#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "m/d/yyyy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "m/d/yyyy h:mm",
        37 => "#,##0_);(#,##0)",
        38 => "#,##0_);[Red](#,##0)",
        39 => "#,##0.00_);(#,##0.00)",
        40 => "#,##0.00_);[Red](#,##0.00)",
        41 => r#"_(* #,##0_);_(* \(#,##0\);_(* "-"_);_(@_)"#,
        42 => r#"_("$"* #,##0_);_("$"* \(#,##0\);_("$"* "-"_);_(@_)"#,
        43 => r#"_(* #,##0.00_);_(* \(#,##0.00\);_(* "-"??_);_(@_)"#,
        44 => r#"_("$"* #,##0.00_);_("$"* \(#,##0.00\);_("$"* "-"??_);_(@_)"#,
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mmss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

/// Show a value in a format. An empty format and "General" are the same.
pub fn format_value(v: &Value, fmt: &str, date1904: bool) -> Formatted {
    match v {
        Value::Empty => Formatted::default(),
        Value::Bool(b) => plain(if *b { "TRUE" } else { "FALSE" }),
        Value::Error(e) => plain(e.as_str()),
        Value::Text(t) => with_format(fmt, |f| f.text(t)),
        Value::Number(n) => {
            if is_general(fmt) {
                return plain(&general(*n));
            }
            with_format(fmt, |f| f.number(*n, date1904))
        }
    }
}

/// Whether a format shows dates or times, which decides how a number in it is
/// edited and how a fill series steps.
pub fn is_date_format(fmt: &str) -> bool {
    if is_general(fmt) {
        return false;
    }
    with_format(fmt, |f| f.sections.first().is_some_and(|s| s.kind == Kind::Date))
}

/// Whether a format's first section has only time parts (no year, month or
/// day), which is how typed input like "13:45" is echoed back.
pub fn is_time_only_format(fmt: &str) -> bool {
    if is_general(fmt) {
        return false;
    }
    with_format(fmt, |f| {
        f.sections.first().is_some_and(|s| {
            s.kind == Kind::Date
                && s.tokens.iter().all(|t| !matches!(t, Tok::Date(DatePart::Year(_) | DatePart::Month(_) | DatePart::Day(_))))
        })
    })
}

/// Whether a format's first section is a percentage.
pub fn is_percent_format(fmt: &str) -> bool {
    !is_general(fmt) && with_format(fmt, |f| f.sections.first().is_some_and(|s| s.percent > 0))
}

fn is_general(fmt: &str) -> bool {
    let t = fmt.trim();
    t.is_empty() || t.eq_ignore_ascii_case("general")
}

fn plain(s: &str) -> Formatted {
    Formatted { text: s.to_string(), color: None }
}

thread_local! {
    static CACHE: RefCell<HashMap<String, Rc<Format>>> = RefCell::new(HashMap::new());
}

/// Run `f` on the parsed form of a format code, parsing it at most once per
/// thread. The cache is dropped wholesale if a workbook somehow has thousands
/// of distinct formats, which keeps it bounded without bookkeeping.
fn with_format<R>(code: &str, f: impl FnOnce(&Format) -> R) -> R {
    let parsed = CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(p) = c.get(code) {
            return p.clone();
        }
        if c.len() > 4096 {
            c.clear();
        }
        let p = Rc::new(Format::parse(code));
        c.insert(code.to_string(), p.clone());
        p
    });
    f(&parsed)
}

/// Excel's General format for a number: at most eleven characters, switching
/// to scientific notation for very large and very small magnitudes. 1/3 shows
/// as 0.333333333 and 123456789012 as 1.23457E+11.
pub fn general(n: f64) -> String {
    if !n.is_finite() {
        return "#NUM!".to_string();
    }
    let n = round15(n);
    if n == 0.0 {
        return "0".to_string();
    }
    let neg = n < 0.0;
    let a = n.abs();
    let e = exponent10(a);
    let sign = if neg { "-" } else { "" };
    // Excel switches to scientific below 1E-05 (0.00001 shows as is,
    // 0.000001 as 1E-06) and at 12 integer digits.
    if !(-5..11).contains(&e) {
        return format!("{sign}{}", scientific(a, 5));
    }
    let int_digits = if e >= 0 { e + 1 } else { 1 };
    let decimals = (10 - int_digits - neg as i32).max(0) as usize;
    let dec = trim_zeros(&format!("{:.*}", decimals, round_half_away(a, decimals as i32)));
    if dec.split('.').next().is_some_and(|i| i.len() > 11) {
        return format!("{sign}{}", scientific(a, 5));
    }
    if e < 0 {
        let sci = scientific(a, 5);
        let sig = |s: &str| s.chars().filter(|c| c.is_ascii_digit()).collect::<String>().trim_start_matches('0').len();
        let sci_mantissa = sci.split('E').next().unwrap_or("");
        if sig(sci_mantissa) > sig(&dec) || dec == "0" {
            return format!("{sign}{sci}");
        }
    }
    format!("{sign}{dec}")
}

/// "1.23457E+11": a mantissa with up to `decimals` places, trailing zeros
/// dropped, and an exponent of at least two digits.
fn scientific(a: f64, decimals: usize) -> String {
    let s = format!("{:.*e}", decimals, a);
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let e: i32 = e.parse().unwrap_or(0);
    format!("{}E{}{:02}", trim_zeros(m), if e < 0 { '-' } else { '+' }, e.abs())
}

fn trim_zeros(s: &str) -> String {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s.to_string() }
}

/// floor(log10(a)) for a positive finite number, exact at powers of ten.
fn exponent10(a: f64) -> i32 {
    let s = format!("{a:e}");
    s.split_once('e').and_then(|(_, e)| e.parse().ok()).unwrap_or(0)
}

/// Round half away from zero at `decimals` places, as Excel does everywhere,
/// on the 15-digit value so that 1.005 rounds to 1.01.
pub fn round_half_away(x: f64, decimals: i32) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let f = 10f64.powi(decimals);
    let scaled = round15(x * f);
    if !scaled.is_finite() {
        return x;
    }
    round15(scaled.round() / f)
}

// ---------------------------------------------------------------------------
// Parsing

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    General,
    Number,
    Date,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DatePart {
    Year(u8),
    Month(u8),
    Day(u8),
    Hour(u8),
    Minute(u8),
    Second(u8),
    ElapsedHours(u8),
    ElapsedMinutes(u8),
    ElapsedSeconds(u8),
    /// Fractional seconds, the number of digits.
    Fraction(u8),
    /// AM/PM (true) or A/P (false), with the case of the code kept.
    AmPm(bool, bool),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Lit(String),
    /// A digit placeholder: '0', '#' or '?'.
    Digit(char),
    Point,
    Percent,
    Exp(bool),
    Slash,
    At,
    General,
    Date(DatePart),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

#[derive(Clone, Debug)]
struct Section {
    kind: Kind,
    tokens: Vec<Tok>,
    color: Option<Rgb>,
    cond: Option<(Cmp, f64)>,
    thousands: bool,
    /// Trailing commas: each divides by a thousand.
    scale: u32,
    percent: u32,
}

#[derive(Clone, Debug)]
struct Format {
    sections: Vec<Section>,
}

/// Split a code at semicolons that are not quoted, escaped or bracketed.
fn split_sections(code: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = code.chars();
    let mut in_quote = false;
    let mut in_bracket = false;
    while let Some(c) = chars.next() {
        let cur = out.last_mut().expect("there is always a section");
        match c {
            '"' if !in_bracket => {
                in_quote = !in_quote;
                cur.push(c);
            }
            '\\' if !in_quote => {
                cur.push(c);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            '[' if !in_quote => {
                in_bracket = true;
                cur.push(c);
            }
            ']' if !in_quote => {
                in_bracket = false;
                cur.push(c);
            }
            ';' if !in_quote && !in_bracket => out.push(String::new()),
            _ => cur.push(c),
        }
    }
    out
}

fn named_color(name: &str) -> Option<Rgb> {
    Some(match name.to_ascii_lowercase().as_str() {
        "black" => 0x000000,
        "blue" => 0x0000FF,
        "cyan" => 0x00FFFF,
        "green" => 0x00FF00,
        "magenta" => 0xFF00FF,
        "red" => 0xFF0000,
        "white" => 0xFFFFFF,
        "yellow" => 0xFFFF00,
        _ => {
            let n: usize = name.to_ascii_lowercase().strip_prefix("color")?.trim().parse().ok()?;
            return indexed_color(n + 7);
        }
    })
}

/// Excel's legacy 64-colour palette, used by `[ColorN]` (N + 7 here) and by
/// indexed colours in .xlsx styles.
pub fn indexed_color(i: usize) -> Option<Rgb> {
    const PALETTE: [Rgb; 64] = [
        0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x000000, 0xFFFFFF, 0xFF0000,
        0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080,
        0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080,
        0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99,
        0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699,
        0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
    ];
    PALETTE.get(i).copied()
}

fn parse_cond(s: &str) -> Option<(Cmp, f64)> {
    let (op, rest) = if let Some(r) = s.strip_prefix("<=") {
        (Cmp::Le, r)
    } else if let Some(r) = s.strip_prefix(">=") {
        (Cmp::Ge, r)
    } else if let Some(r) = s.strip_prefix("<>") {
        (Cmp::Ne, r)
    } else if let Some(r) = s.strip_prefix('<') {
        (Cmp::Lt, r)
    } else if let Some(r) = s.strip_prefix('>') {
        (Cmp::Gt, r)
    } else {
        let r = s.strip_prefix('=')?;
        (Cmp::Eq, r)
    };
    Some((op, rest.trim().parse().ok()?))
}

impl Format {
    fn parse(code: &str) -> Format {
        let sections = split_sections(code).iter().map(|s| Section::parse(s)).collect();
        Format { sections }
    }

    /// The section for a number and whether it shows the number's sign
    /// itself (the first section of a multi-section format does not).
    fn pick(&self, n: f64) -> (&Section, bool) {
        let s = &self.sections;
        let has_cond = s.iter().any(|x| x.cond.is_some());
        if has_cond {
            for sec in s.iter().take(2) {
                if let Some((op, v)) = sec.cond {
                    let hit = match op {
                        Cmp::Lt => n < v,
                        Cmp::Le => n <= v,
                        Cmp::Gt => n > v,
                        Cmp::Ge => n >= v,
                        Cmp::Eq => n == v,
                        Cmp::Ne => n != v,
                    };
                    if hit {
                        // A section chosen by a negative-only condition shows
                        // the magnitude, the way the plain negative section does.
                        let neg_only = matches!(op, Cmp::Lt | Cmp::Le) && v <= 0.0;
                        return (sec, !neg_only);
                    }
                } else {
                    return (sec, true);
                }
            }
            let last = s.iter().rev().find(|x| x.kind != Kind::Text).unwrap_or(&s[0]);
            return (last, true);
        }
        let numeric: Vec<&Section> = s.iter().take(3).collect();
        match numeric.len() {
            0 => (&s[0], true),
            1 => (numeric[0], true),
            2 => {
                if n < 0.0 {
                    (numeric[1], false)
                } else {
                    (numeric[0], true)
                }
            }
            _ => {
                if n > 0.0 {
                    (numeric[0], true)
                } else if n < 0.0 {
                    (numeric[1], false)
                } else {
                    (numeric[2], true)
                }
            }
        }
    }

    fn number(&self, n: f64, date1904: bool) -> Formatted {
        let (sec, signed) = self.pick(n);
        // A two-or-more section format with an empty negative section shows
        // nothing for negatives, which is a legitimate way to hide them.
        let v = if signed { n } else { n.abs() };
        let text = sec.render_number(v, date1904);
        Formatted { text, color: sec.color }
    }

    fn text(&self, t: &str) -> Formatted {
        let text_section = self.sections.get(3).or_else(|| self.sections.iter().find(|s| s.tokens.contains(&Tok::At)));
        match text_section {
            Some(sec) => {
                let mut out = String::new();
                for tok in &sec.tokens {
                    match tok {
                        Tok::At => out.push_str(t),
                        Tok::Lit(l) => out.push_str(l),
                        _ => {}
                    }
                }
                Formatted { text: out, color: sec.color }
            }
            None => Formatted { text: t.to_string(), color: None },
        }
    }
}

impl Section {
    fn parse(src: &str) -> Section {
        let mut tokens = Vec::new();
        let mut color = None;
        let mut cond = None;
        let chars: Vec<char> = src.chars().collect();
        let mut i = 0;
        let mut lit = String::new();
        let flush = |lit: &mut String, tokens: &mut Vec<Tok>| {
            if !lit.is_empty() {
                tokens.push(Tok::Lit(std::mem::take(lit)));
            }
        };
        while i < chars.len() {
            let c = chars[i];
            let rest: String = chars[i..].iter().collect();
            let lower = rest.to_ascii_lowercase();
            match c {
                '"' => {
                    let mut j = i + 1;
                    while j < chars.len() && chars[j] != '"' {
                        lit.push(chars[j]);
                        j += 1;
                    }
                    i = j + 1;
                }
                '\\' => {
                    if let Some(n) = chars.get(i + 1) {
                        lit.push(*n);
                    }
                    i += 2;
                }
                '_' => {
                    // Skip the width of the next character: a space is the
                    // closest a string can get.
                    lit.push(' ');
                    i += 2;
                }
                '*' => {
                    // Repeat-to-fill needs the column width, which a string
                    // does not have. A single fill character keeps the spacing.
                    if let Some(n) = chars.get(i + 1)
                        && *n != ' '
                    {
                        lit.push(*n);
                    }
                    i += 2;
                }
                '[' => {
                    let end = chars[i..].iter().position(|&x| x == ']').map(|p| i + p).unwrap_or(chars.len());
                    let inner: String = chars[i + 1..end.min(chars.len())].iter().collect();
                    let li = inner.to_ascii_lowercase();
                    if let Some(cur) = inner.strip_prefix('$') {
                        // [$€-407]: the symbol before the dash is shown, the
                        // locale after it is not.
                        lit.push_str(cur.split('-').next().unwrap_or(""));
                    } else if li.chars().all(|x| x == 'h') && !li.is_empty() {
                        flush(&mut lit, &mut tokens);
                        tokens.push(Tok::Date(DatePart::ElapsedHours(li.len() as u8)));
                    } else if li.chars().all(|x| x == 'm') && !li.is_empty() {
                        flush(&mut lit, &mut tokens);
                        tokens.push(Tok::Date(DatePart::ElapsedMinutes(li.len() as u8)));
                    } else if li.chars().all(|x| x == 's') && !li.is_empty() {
                        flush(&mut lit, &mut tokens);
                        tokens.push(Tok::Date(DatePart::ElapsedSeconds(li.len() as u8)));
                    } else if let Some(c2) = parse_cond(&inner) {
                        cond = Some(c2);
                    } else if let Some(col) = named_color(&inner) {
                        color = Some(col);
                    }
                    i = end + 1;
                }
                '0' | '#' | '?' => {
                    flush(&mut lit, &mut tokens);
                    tokens.push(Tok::Digit(c));
                    i += 1;
                }
                '.' => {
                    // ".0" after seconds is a fraction of a second.
                    let after_seconds = tokens.iter().rev().find(|t| !matches!(t, Tok::Lit(_))).is_some_and(|t| {
                        matches!(t, Tok::Date(DatePart::Second(_) | DatePart::ElapsedSeconds(_)))
                    });
                    if after_seconds && chars.get(i + 1) == Some(&'0') {
                        flush(&mut lit, &mut tokens);
                        let n = chars[i + 1..].iter().take_while(|&&x| x == '0').count();
                        tokens.push(Tok::Date(DatePart::Fraction(n as u8)));
                        i += 1 + n;
                    } else {
                        flush(&mut lit, &mut tokens);
                        tokens.push(Tok::Point);
                        i += 1;
                    }
                }
                ',' => {
                    flush(&mut lit, &mut tokens);
                    tokens.push(Tok::Lit(",".into()));
                    i += 1;
                }
                '%' => {
                    flush(&mut lit, &mut tokens);
                    tokens.push(Tok::Percent);
                    i += 1;
                }
                '/' => {
                    flush(&mut lit, &mut tokens);
                    tokens.push(Tok::Slash);
                    i += 1;
                }
                '@' => {
                    flush(&mut lit, &mut tokens);
                    tokens.push(Tok::At);
                    i += 1;
                }
                'E' | 'e' if matches!(chars.get(i + 1), Some('+') | Some('-')) => {
                    flush(&mut lit, &mut tokens);
                    tokens.push(Tok::Exp(chars[i + 1] == '+'));
                    i += 2;
                }
                _ if lower.starts_with("general") => {
                    flush(&mut lit, &mut tokens);
                    tokens.push(Tok::General);
                    i += 7;
                }
                _ if lower.starts_with("am/pm") => {
                    flush(&mut lit, &mut tokens);
                    tokens.push(Tok::Date(DatePart::AmPm(true, c.is_ascii_uppercase())));
                    i += 5;
                }
                _ if lower.starts_with("a/p") => {
                    flush(&mut lit, &mut tokens);
                    tokens.push(Tok::Date(DatePart::AmPm(false, c.is_ascii_uppercase())));
                    i += 3;
                }
                'y' | 'Y' | 'm' | 'M' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' => {
                    flush(&mut lit, &mut tokens);
                    let lc = c.to_ascii_lowercase();
                    let n = chars[i..].iter().take_while(|x| x.to_ascii_lowercase() == lc).count();
                    let n8 = n.min(255) as u8;
                    tokens.push(Tok::Date(match lc {
                        'y' => DatePart::Year(if n <= 2 { 2 } else { 4 }),
                        'm' => DatePart::Month(n8.min(5)),
                        'd' => DatePart::Day(n8.min(4)),
                        'h' => DatePart::Hour(n8.min(2)),
                        _ => DatePart::Second(n8.min(2)),
                    }));
                    i += n;
                }
                _ => {
                    lit.push(c);
                    i += 1;
                }
            }
        }
        flush(&mut lit, &mut tokens);
        resolve_minutes(&mut tokens);

        let has_date = tokens.iter().any(|t| matches!(t, Tok::Date(_)));
        let has_digits = tokens.iter().any(|t| matches!(t, Tok::Digit(_)));
        let kind = if has_date {
            Kind::Date
        } else if tokens.contains(&Tok::General) {
            Kind::General
        } else if has_digits {
            Kind::Number
        } else if tokens.contains(&Tok::At) {
            Kind::Text
        } else {
            Kind::General
        };
        let mut sec = Section { kind, tokens, color, cond, thousands: false, scale: 0, percent: 0 };
        if kind == Kind::Number {
            sec.classify_commas();
        }
        sec.percent = sec.tokens.iter().filter(|t| **t == Tok::Percent).count() as u32;
        sec
    }

    /// A comma between digit placeholders turns on thousands separators; a
    /// comma after the last placeholder scales by a thousand. Either way the
    /// comma itself is not shown.
    fn classify_commas(&mut self) {
        let comma = Tok::Lit(",".into());
        let mut remove = Vec::new();
        for i in 0..self.tokens.len() {
            if self.tokens[i] != comma || !self.tokens[..i].iter().any(|t| matches!(t, Tok::Digit(_))) {
                continue;
            }
            let next = self.tokens[i + 1..].iter().find(|t| **t != comma);
            if matches!(next, Some(Tok::Digit(_))) {
                self.thousands = true;
            } else {
                self.scale += 1;
            }
            remove.push(i);
        }
        for i in remove.into_iter().rev() {
            self.tokens.remove(i);
        }
    }

    fn render_number(&self, v: f64, date1904: bool) -> String {
        match self.kind {
            Kind::General | Kind::Text => {
                let mut out = String::new();
                let mut shown = false;
                for t in &self.tokens {
                    match t {
                        Tok::Lit(l) => out.push_str(l),
                        Tok::General | Tok::At if !shown => {
                            out.push_str(&general(v));
                            shown = true;
                        }
                        _ => {}
                    }
                }
                out
            }
            Kind::Date => self.render_date(v, date1904),
            Kind::Number => self.render_digits(v),
        }
    }

    fn render_digits(&self, v: f64) -> String {
        let mut x = v * 100f64.powi(self.percent as i32) / 1000f64.powi(self.scale as i32);
        let neg = x < 0.0;
        x = x.abs();
        let toks = &self.tokens;
        let exp_pos = toks.iter().position(|t| matches!(t, Tok::Exp(_)));
        let slash_pos = toks.iter().position(|t| *t == Tok::Slash);
        let body = if let Some(sp) = slash_pos {
            self.render_fraction(x, sp)
        } else if let Some(ep) = exp_pos {
            self.render_exponent(x, ep)
        } else {
            let point = toks.iter().position(|t| *t == Tok::Point).unwrap_or(toks.len());
            let decimals = toks[point..].iter().filter(|t| matches!(t, Tok::Digit(_))).count();
            let r = round_half_away(x, decimals as i32);
            let s = format!("{:.*}", decimals, r);
            let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
            let int = if int == "0" { "" } else { int };
            let mut out = self.place_int(&toks[..point], int);
            if point < toks.len() {
                out.push_str(&self.place_frac(&toks[point..], frac));
            }
            out
        };
        // A minus sign only when something nonzero is shown.
        let shows_nonzero = body.chars().any(|c| c.is_ascii_digit() && c != '0');
        if neg && shows_nonzero { format!("-{body}") } else { body }
    }

    /// Place integer digits into the placeholders of `toks` (everything before
    /// the point), right-aligned, with any overflow going to the first one.
    fn place_int(&self, toks: &[Tok], digits: &str) -> String {
        let n_ph = toks.iter().filter(|t| matches!(t, Tok::Digit(_))).count();
        let mut digits: Vec<char> = digits.chars().collect();
        if self.thousands {
            // Pad with the zeros '0' placeholders demand, then group.
            let zeros = toks.iter().filter(|t| **t == Tok::Digit('0')).count();
            while digits.len() < zeros {
                digits.insert(0, '0');
            }
            let mut grouped = String::new();
            for (i, d) in digits.iter().enumerate() {
                if i > 0 && (digits.len() - i).is_multiple_of(3) {
                    grouped.push(',');
                }
                grouped.push(*d);
            }
            let mut out = String::new();
            let mut placed = false;
            for t in toks {
                match t {
                    Tok::Digit(c) => {
                        if !placed {
                            if grouped.is_empty() && *c == '?' {
                                out.push(' ');
                            }
                            out.push_str(&grouped);
                            placed = true;
                        }
                    }
                    other => push_lit(&mut out, other),
                }
            }
            return out;
        }
        let mut out = String::new();
        let mut ph_index = 0;
        let extra = digits.len().saturating_sub(n_ph);
        for t in toks {
            match t {
                Tok::Digit(c) => {
                    if ph_index == 0 && extra > 0 {
                        out.extend(digits.drain(..extra));
                    }
                    // Placeholders left of the digits get padding.
                    let slots_left = n_ph - ph_index;
                    if slots_left > digits.len() {
                        match c {
                            '0' => out.push('0'),
                            '?' => out.push(' '),
                            _ => {}
                        }
                    } else if !digits.is_empty() {
                        out.push(digits.remove(0));
                    }
                    ph_index += 1;
                }
                other => push_lit(&mut out, other),
            }
        }
        out
    }

    /// Place decimal digits after the point, left-aligned; trailing zeros are
    /// dropped for '#' and turned into spaces for '?'.
    fn place_frac(&self, toks: &[Tok], digits: &str) -> String {
        let digits: Vec<char> = digits.chars().collect();
        let ph: Vec<char> = toks.iter().filter_map(|t| if let Tok::Digit(c) = t { Some(*c) } else { None }).collect();
        let mut keep = digits.len();
        while keep > 0 && digits[keep - 1] == '0' && ph.get(keep - 1).is_some_and(|c| *c != '0') {
            keep -= 1;
        }
        let mut out = String::new();
        let mut i = 0;
        for t in toks {
            match t {
                Tok::Point => out.push('.'),
                Tok::Digit(c) => {
                    if i < keep {
                        out.push(digits[i]);
                    } else if *c == '?' {
                        out.push(' ');
                    } else if *c == '0' {
                        out.push('0');
                    }
                    i += 1;
                }
                other => push_lit(&mut out, other),
            }
        }
        out
    }

    fn render_exponent(&self, x: f64, ep: usize) -> String {
        let toks = &self.tokens;
        let point = toks[..ep].iter().position(|t| *t == Tok::Point).unwrap_or(ep);
        let int_ph = toks[..point].iter().filter(|t| matches!(t, Tok::Digit(_))).count().max(1);
        let decimals = toks[point..ep].iter().filter(|t| matches!(t, Tok::Digit(_))).count();
        let exp_digits = toks[ep..].iter().filter(|t| matches!(t, Tok::Digit(_))).count().max(1);
        let plus = matches!(toks[ep], Tok::Exp(true));
        let (mut mant, mut e) = if x == 0.0 { (0.0, 0) } else { (x / 10f64.powi(exponent10(x)), exponent10(x)) };
        // "##0.0E+0" puts the exponent on multiples of the integer width.
        if int_ph > 1 && x != 0.0 {
            let shift = e.rem_euclid(int_ph as i32);
            e -= shift;
            mant *= 10f64.powi(shift);
        }
        let mut m = round_half_away(mant, decimals as i32);
        if m >= 10f64.powi(int_ph as i32) && x != 0.0 {
            m /= 10f64.powi(int_ph as i32);
            e += int_ph as i32;
            m = round_half_away(m, decimals as i32);
        }
        let s = format!("{:.*}", decimals, m);
        let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
        let mut out = self.place_int(&toks[..point], if int == "0" && toks[..point].iter().all(|t| *t != Tok::Digit('0')) { "" } else { int });
        if point < ep {
            out.push_str(&self.place_frac(&toks[point..ep], frac));
        }
        out.push('E');
        out.push_str(if e < 0 {
            "-"
        } else if plus {
            "+"
        } else {
            ""
        });
        out.push_str(&format!("{:0width$}", e.abs(), width = exp_digits));
        for t in &toks[ep + 1..] {
            if !matches!(t, Tok::Digit(_)) {
                push_lit(&mut out, t);
            }
        }
        out
    }

    /// "# ?/?", "# ??/??", "?/8": a whole part (when the code has one), then a
    /// numerator over the closest denominator the placeholders allow.
    fn render_fraction(&self, x: f64, sp: usize) -> String {
        let toks = &self.tokens;
        // The numerator is the run of placeholders right before the slash; any
        // placeholders before that, separated by a literal, are the whole part.
        let mut num_start = sp;
        while num_start > 0 && matches!(toks[num_start - 1], Tok::Digit(_)) {
            num_start -= 1;
        }
        let has_whole = toks[..num_start].iter().any(|t| matches!(t, Tok::Digit(_)));
        let den_toks = &toks[sp + 1..];
        let den_ph = den_toks.iter().take_while(|t| matches!(t, Tok::Digit(_))).count();
        let fixed_den: Option<u64> = den_toks
            .iter()
            .take_while(|t| matches!(t, Tok::Lit(_)))
            .filter_map(|t| if let Tok::Lit(l) = t { l.trim().parse().ok() } else { None })
            .next();
        let (whole, frac) = if has_whole { (x.trunc(), x.fract()) } else { (0.0, x) };
        let (mut n, d) = match fixed_den {
            Some(d) if den_ph == 0 => ((frac * d as f64).round() as u64, d),
            _ => best_fraction(frac, 10u64.pow(den_ph.max(1) as u32) - 1),
        };
        let mut whole = whole as u64;
        if has_whole && n == d && d > 0 {
            whole += 1;
            n = 0;
        }
        let num_ph = sp - num_start;
        let mut out = String::new();
        if has_whole {
            let whole_s = if whole == 0 { String::new() } else { whole.to_string() };
            out.push_str(&self.place_int(&toks[..num_start], &whole_s));
        } else {
            for t in &toks[..num_start] {
                push_lit(&mut out, t);
            }
        }
        if has_whole && n == 0 {
            // A whole number shows no fraction, just spaces where it would be.
            out.push_str(&" ".repeat(num_ph + 1 + den_ph.max(fixed_den.map_or(0, |d| d.to_string().len()))));
            if whole == 0 {
                out = out.trim_end().to_string();
                out.push('0');
            }
            return out;
        }
        out.push_str(&format!("{:>width$}", n, width = num_ph));
        out.push('/');
        if fixed_den.is_some() && den_ph == 0 {
            for t in den_toks {
                push_lit(&mut out, t);
            }
        } else {
            out.push_str(&format!("{:<width$}", d, width = den_ph));
            for t in &den_toks[den_ph..] {
                push_lit(&mut out, t);
            }
        }
        out
    }

    fn render_date(&self, v: f64, date1904: bool) -> String {
        if v < 0.0 || (!date1904 && v > date::MAX_SERIAL) {
            return "#".repeat(11);
        }
        let frac_digits = self
            .tokens
            .iter()
            .find_map(|t| if let Tok::Date(DatePart::Fraction(n)) = t { Some(*n) } else { None })
            .unwrap_or(0) as u32;
        // Round the whole serial to what is shown (whole seconds, or the
        // fraction digits asked for) so that 23:59:59.7 rolls into the next day.
        let unit = 86_400.0 * 10f64.powi(frac_digits as i32);
        let ticks = (v * unit).round();
        let day = (ticks / unit).floor();
        let tod = ticks - day * unit;
        let per_sec = 10f64.powi(frac_digits as i32);
        let secs_total = (tod / per_sec).floor() as u64;
        let sub = (tod - secs_total as f64 * per_sec) as u64;
        let (hh, mm, ss) = (secs_total / 3600, (secs_total / 60) % 60, secs_total % 60);
        let elapsed_secs = (ticks / per_sec).floor() as u64;
        let ymd = date::ymd_from_serial(day, date1904);
        let has_ampm = self.tokens.iter().any(|t| matches!(t, Tok::Date(DatePart::AmPm(..))));
        let mut out = String::new();
        for t in &self.tokens {
            match t {
                Tok::Date(p) => {
                    let (y, mo, d) = ymd.unwrap_or((1900, 1, 0));
                    match *p {
                        DatePart::Year(2) => out.push_str(&format!("{:02}", y.rem_euclid(100))),
                        DatePart::Year(_) => out.push_str(&format!("{y:04}")),
                        DatePart::Month(1) => out.push_str(&mo.to_string()),
                        DatePart::Month(2) => out.push_str(&format!("{mo:02}")),
                        DatePart::Month(3) => out.push_str(&MONTHS[(mo as usize + 11) % 12][..3]),
                        DatePart::Month(4) => out.push_str(MONTHS[(mo as usize + 11) % 12]),
                        DatePart::Month(_) => out.push_str(&MONTHS[(mo as usize + 11) % 12][..1]),
                        DatePart::Day(1) => out.push_str(&d.to_string()),
                        DatePart::Day(2) => out.push_str(&format!("{d:02}")),
                        DatePart::Day(n) => {
                            let wd = date::weekday_sun0(day, date1904) as usize;
                            out.push_str(if n == 3 { &DAYS[wd][..3] } else { DAYS[wd] });
                        }
                        DatePart::Hour(n) => {
                            let h = if has_ampm { (hh + 11) % 12 + 1 } else { hh };
                            out.push_str(&if n >= 2 { format!("{h:02}") } else { h.to_string() });
                        }
                        DatePart::Minute(n) => out.push_str(&if n >= 2 { format!("{mm:02}") } else { mm.to_string() }),
                        DatePart::Second(n) => out.push_str(&if n >= 2 { format!("{ss:02}") } else { ss.to_string() }),
                        DatePart::ElapsedHours(n) => out.push_str(&format!("{:0w$}", elapsed_secs / 3600, w = n as usize)),
                        DatePart::ElapsedMinutes(n) => out.push_str(&format!("{:0w$}", elapsed_secs / 60, w = n as usize)),
                        DatePart::ElapsedSeconds(n) => out.push_str(&format!("{:0w$}", elapsed_secs, w = n as usize)),
                        DatePart::Fraction(n) => out.push_str(&format!(".{:0w$}", sub, w = n as usize)),
                        DatePart::AmPm(full, upper) => {
                            let pm = hh >= 12;
                            let s = match (full, pm) {
                                (true, false) => "AM",
                                (true, true) => "PM",
                                (false, false) => "A",
                                (false, true) => "P",
                            };
                            out.push_str(&if upper { s.to_string() } else { s.to_ascii_lowercase() });
                        }
                    }
                }
                Tok::Digit(c) => out.push(*c),
                other => push_lit(&mut out, other),
            }
        }
        out
    }
}

fn push_lit(out: &mut String, t: &Tok) {
    match t {
        Tok::Lit(l) => out.push_str(l),
        Tok::Point => out.push('.'),
        Tok::Percent => out.push('%'),
        Tok::Slash => out.push('/'),
        _ => {}
    }
}

/// 'm' means minutes right after an hour or right before a second, and months
/// everywhere else.
fn resolve_minutes(tokens: &mut [Tok]) {
    let date_idx: Vec<usize> = tokens.iter().enumerate().filter(|(_, t)| matches!(t, Tok::Date(_))).map(|(i, _)| i).collect();
    for (k, &i) in date_idx.iter().enumerate() {
        let Tok::Date(DatePart::Month(n)) = tokens[i] else { continue };
        if n > 2 {
            continue;
        }
        let prev_hour = k > 0
            && matches!(tokens[date_idx[k - 1]], Tok::Date(DatePart::Hour(_) | DatePart::ElapsedHours(_)));
        let next_sec = date_idx
            .get(k + 1)
            .is_some_and(|&j| matches!(tokens[j], Tok::Date(DatePart::Second(_) | DatePart::ElapsedSeconds(_))));
        if prev_hour || next_sec {
            tokens[i] = Tok::Date(DatePart::Minute(n));
        }
    }
}

/// The closest fraction to `x` (0 <= x < 1, or any x without a whole part)
/// with a denominator no larger than `max_den`, by walking the Stern-Brocot
/// tree through continued fractions.
fn best_fraction(x: f64, max_den: u64) -> (u64, u64) {
    let whole = x.floor();
    let f = x - whole;
    let (mut best_n, mut best_d, mut best_err) = (0u64, 1u64, f);
    for d in 1..=max_den.min(9999) {
        let n = (f * d as f64).round();
        let err = (f - n / d as f64).abs();
        if err < best_err - 1e-12 {
            best_err = err;
            best_n = n as u64;
            best_d = d;
            if err < 1e-12 {
                break;
            }
        }
    }
    (best_n + whole as u64 * best_d, best_d)
}

pub(crate) const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
pub(crate) const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

#[cfg(test)]
mod tests {
    use super::*;

    fn f(n: f64, code: &str) -> String {
        format_value(&Value::Number(n), code, false).text
    }

    #[test]
    fn general_matches_excel() {
        assert_eq!(general(0.1 + 0.2), "0.3");
        assert_eq!(general(1.0 / 3.0), "0.333333333");
        assert_eq!(general(-1.0 / 3.0), "-0.33333333");
        assert_eq!(general(2.0 / 3.0), "0.666666667");
        assert_eq!(general(123456789012.0), "1.23457E+11");
        assert_eq!(general(12345678901.0), "12345678901");
        assert_eq!(general(1234567.891234), "1234567.891");
        assert_eq!(general(0.0001234), "0.0001234");
        assert_eq!(general(1.234e-7), "1.234E-07");
        assert_eq!(general(1e-20), "1E-20");
        assert_eq!(general(42.0), "42");
        assert_eq!(general(-7.5), "-7.5");
        assert_eq!(general(1e15), "1E+15");
    }

    #[test]
    fn number_codes() {
        assert_eq!(f(1234.567, "#,##0.00"), "1,234.57");
        assert_eq!(f(1234.567, "0"), "1235");
        assert_eq!(f(2.5, "0"), "3");
        assert_eq!(f(-2.5, "0"), "-3");
        assert_eq!(f(0.5, "0.00"), "0.50");
        assert_eq!(f(0.5, "#.##"), ".5");
        assert_eq!(f(1234567.0, "#,##0"), "1,234,567");
        assert_eq!(f(0.0, "#,##0"), "0");
        assert_eq!(f(0.256, "0%"), "26%");
        assert_eq!(f(0.256, "0.00%"), "25.60%");
        assert_eq!(f(12345.0, "0.00E+00"), "1.23E+04");
        assert_eq!(f(0.000123, "0.00E+00"), "1.23E-04");
        assert_eq!(f(12345.0, "##0.0E+0"), "12.3E+3");
        assert_eq!(f(1234.5, "$#,##0.00"), "$1,234.50");
        assert_eq!(f(-1234.5, "$#,##0.00_);($#,##0.00)"), "($1,234.50)");
        assert_eq!(f(1234.5, "$#,##0.00_);($#,##0.00)"), "$1,234.50 ");
        assert_eq!(f(1234.5, "[$€-407]#,##0.00"), "€1,234.50");
        assert_eq!(f(1234567.0, "#,##0,"), "1,235");
        assert_eq!(f(1234567.0, "0.0,,\"M\""), "1.2M");
        assert_eq!(f(5.0, "000-00"), "000-05");
        assert_eq!(f(5551234567.0, "(###) ###-####"), "(555) 123-4567");
        assert_eq!(f(1.5, "0.0?"), "1.5 ");
        assert_eq!(f(-0.001, "0.00"), "0.00");
    }

    #[test]
    fn sections_colors_and_conditions() {
        let code = "[Blue]0.00;[Red]-0.00;\"zero\";\"text: \"@";
        assert_eq!(format_value(&Value::Number(-3.0), code, false), Formatted { text: "-3.00".into(), color: Some(0xFF0000) });
        assert_eq!(format_value(&Value::Number(3.0), code, false).color, Some(0x0000FF));
        assert_eq!(f(0.0, code), "zero");
        assert_eq!(format_value(&Value::Text("hi".into()), code, false).text, "text: hi");
        assert_eq!(f(150.0, "[>100]\"big\";\"small\""), "big");
        assert_eq!(f(50.0, "[>100]\"big\";\"small\""), "small");
        assert_eq!(f(5.0, "[Color10]0"), "5");
        assert_eq!(format_value(&Value::Number(5.0), "[Color10]0", false).color, Some(0x008000));
        assert_eq!(f(-5.0, "0;;"), "");
        assert_eq!(format_value(&Value::Text("abc".into()), "0.00", false).text, "abc");
        assert_eq!(format_value(&Value::Bool(true), "0.00", false).text, "TRUE");
    }

    #[test]
    fn accounting_layout() {
        let acc = PRESETS[3].1;
        assert_eq!(f(1234.5, acc), " $1,234.50 ");
        assert_eq!(f(-1234.5, acc), " $(1,234.50)");
        assert_eq!(f(0.0, acc), " $-   ");
    }

    #[test]
    fn fractions() {
        assert_eq!(f(1.5, "# ?/?"), "1 1/2");
        assert_eq!(f(0.75, "?/?"), "3/4");
        assert_eq!(f(5.4321, "# ??/??"), "5 35/81");
        assert_eq!(f(0.3, "# ??/??"), "  3/10");
        assert_eq!(f(0.625, "?/8"), "5/8");
        assert_eq!(f(2.0, "# ?/?"), "2    ");
    }

    #[test]
    fn dates_and_times() {
        let d = 45356.0; // 2024-03-05, a Tuesday
        assert_eq!(f(d, "m/d/yyyy"), "3/5/2024");
        assert_eq!(f(d, "dddd, mmmm d, yyyy"), "Tuesday, March 5, 2024");
        assert_eq!(f(d, "ddd dd-mmm-yy"), "Tue 05-Mar-24");
        assert_eq!(f(d, "mmmmm"), "M");
        assert_eq!(f(d, "yyyy-mm-dd"), "2024-03-05");
        let t = d + (13.0 * 3600.0 + 5.0 * 60.0 + 9.0) / 86400.0;
        assert_eq!(f(t, "h:mm"), "13:05");
        assert_eq!(f(t, "hh:mm:ss"), "13:05:09");
        assert_eq!(f(t, "h:mm AM/PM"), "1:05 PM");
        assert_eq!(f(t, "h:mm a/p"), "1:05 p");
        assert_eq!(f(0.0, "h:mm AM/PM"), "12:00 AM");
        assert_eq!(f(1.5, "[h]:mm"), "36:00");
        assert_eq!(f(1.5 / 24.0, "[mm]:ss"), "90:00");
        assert_eq!(f(0.5 / 86400.0 + 1.25 / 86400.0, "mm:ss.0"), "00:01.8");
        assert_eq!(f(60.0, "yyyy-mm-dd"), "1900-02-29");
        assert_eq!(f(0.0, "m/d/yyyy"), "1/0/1900");
        assert_eq!(f(-1.0, "m/d/yyyy"), "###########");
        assert_eq!(format_value(&Value::Number(0.0), "m/d/yyyy", true).text, "1/1/1904");
        assert!(is_date_format("m/d/yyyy"));
        assert!(is_date_format("[h]:mm"));
        assert!(!is_date_format("0.00"));
        assert!(!is_date_format("\"m\"0"));
        assert!(is_time_only_format("h:mm"));
        assert!(!is_time_only_format("m/d/yyyy h:mm"));
        assert!(is_percent_format("0%"));
    }

    #[test]
    fn builtins_parse() {
        for id in 0..50 {
            if let Some(code) = builtin(id) {
                let _ = format_value(&Value::Number(1234.5), code, false);
            }
        }
        assert_eq!(f(45356.0, builtin(14).unwrap()), "3/5/2024");
        assert_eq!(f(45356.0, builtin(15).unwrap()), "5-Mar-24");
        assert_eq!(f(0.5, builtin(18).unwrap()), "12:00 PM");
        assert_eq!(format_value(&Value::Text("x".into()), "@", false).text, "x");
        assert_eq!(f(12.0, "@"), "12");
    }
}
