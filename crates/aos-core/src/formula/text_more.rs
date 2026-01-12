//! The remaining text functions: TEXTBEFORE, TEXTAFTER, TEXTSPLIT, CLEAN,
//! NUMBERVALUE, FIXED, DOLLAR, UNICHAR, UNICODE, ARRAYTOTEXT and
//! VALUETOTEXT.

use super::array::{array_arg, array_out};
use super::eval::{Ctx, number_text, to_text};
use super::functions::{Entry, arg, chars};
use super::parser::Expr;
use super::stats::{flag, func};
use crate::numfmt::round_half_away;
use crate::value::{CellError, Value};

/// The delimiters of TEXTBEFORE, TEXTAFTER and TEXTSPLIT: one text or an
/// array of them.
fn delimiters(cx: &mut Ctx, e: &Expr) -> Result<Vec<Vec<char>>, CellError> {
    array_arg(cx, e)?.data.iter().map(|v| to_text(v).map(|t| chars(&t))).collect()
}

/// The match mode argument: 0 matches case, 1 ignores it.
fn ignore_case(cx: &mut Ctx, a: &[Expr], i: usize) -> Result<bool, CellError> {
    let m = cx.num_or(a, i, 0.0)?.trunc();
    if m != 0.0 && m != 1.0 {
        return Err(CellError::Value);
    }
    Ok(m == 1.0)
}

fn fold(c: char, ci: bool) -> char {
    if ci { c.to_lowercase().next().unwrap_or(c) } else { c }
}

/// Where the delimiters occur in `text`, left to right without overlap, as
/// character spans. At one position the longest delimiter wins.
fn occurrences(text: &[char], delims: &[Vec<char>], ci: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let hit = delims
            .iter()
            .filter(|d| !d.is_empty() && i + d.len() <= text.len() && d.iter().zip(&text[i..]).all(|(x, y)| fold(*x, ci) == fold(*y, ci)))
            .map(Vec::len)
            .max();
        match hit {
            Some(len) => {
                out.push((i, i + len));
                i += len;
            }
            None => i += 1,
        }
    }
    out
}

/// TEXTBEFORE and TEXTAFTER: the text before or after the chosen
/// occurrence of a delimiter.
fn before_after(cx: &mut Ctx, a: &[Expr], before: bool) -> Result<Value, CellError> {
    let text = chars(&cx.text(&a[0])?);
    let delims = delimiters(cx, &a[1])?;
    let instance = cx.num_or(a, 2, 1.0)?.trunc();
    let ci = ignore_case(cx, a, 3)?;
    let match_end = flag(cx, a, 4, false)?;
    if instance == 0.0 || instance.abs() > text.len().max(1) as f64 {
        return Err(CellError::Value);
    }
    let len = text.len();
    let found = if delims.iter().any(Vec::is_empty) {
        // An empty delimiter matches at once: at the start reading forward,
        // at the end reading back.
        Some(if instance > 0.0 { (0, 0) } else { (len, len) })
    } else {
        let occ = occurrences(&text, &delims, ci);
        let k = instance.abs() as usize;
        if k <= occ.len() {
            Some(if instance > 0.0 { occ[k - 1] } else { occ[occ.len() - k] })
        } else if match_end && k == occ.len() + 1 {
            Some(if instance > 0.0 { (len, len) } else { (0, 0) })
        } else {
            None
        }
    };
    match found {
        Some((s, e)) => Ok(Value::Text(if before { text[..s].iter().collect() } else { text[e..].iter().collect() })),
        None => match arg(a, 5) {
            Some(e) => Ok(cx.value(e)),
            None => Err(CellError::NA),
        },
    }
}

func!(textbefore(cx, a) -> Value { before_after(cx, a, true) });

func!(textafter(cx, a) -> Value { before_after(cx, a, false) });

fn split(text: &[char], delims: &[Vec<char>], ci: bool, ignore_empty: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0;
    for (s, e) in occurrences(text, delims, ci) {
        out.push(text[from..s].iter().collect::<String>());
        from = e;
    }
    out.push(text[from..].iter().collect());
    if ignore_empty {
        out.retain(|p| !p.is_empty());
    }
    out
}

func!(textsplit(cx, a) -> super::eval::V {
    let text = chars(&cx.text(&a[0])?);
    let cols = match arg(a, 1) {
        Some(e) => delimiters(cx, e)?,
        None => Vec::new(),
    };
    let rows = match arg(a, 2) {
        Some(e) => delimiters(cx, e)?,
        None => Vec::new(),
    };
    if (cols.is_empty() && rows.is_empty()) || cols.iter().chain(&rows).any(Vec::is_empty) {
        return Err(CellError::Value);
    }
    let ignore_empty = flag(cx, a, 3, false)?;
    let ci = ignore_case(cx, a, 4)?;
    let pad = match arg(a, 5) {
        Some(e) => cx.value(e),
        None => Value::Error(CellError::NA),
    };
    let lines: Vec<Vec<String>> =
        split(&text, &rows, ci, ignore_empty).iter().map(|line| split(&chars(line), &cols, ci, ignore_empty)).filter(|l| !(ignore_empty && l.is_empty())).collect();
    if lines.is_empty() {
        return Err(CellError::Value);
    }
    let width = lines.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut data = Vec::with_capacity(lines.len() * width);
    for line in &lines {
        for i in 0..width {
            data.push(line.get(i).map_or_else(|| pad.clone(), |s| Value::Text(s.clone())));
        }
    }
    Ok(array_out(lines.len(), width, data))
});

func!(clean(cx, a) -> Value { Ok(Value::Text(cx.text(&a[0])?.chars().filter(|&c| c as u32 >= 32).collect())) });

func!(unichar(cx, a) -> Value {
    let n = cx.num(&a[0])?.trunc();
    if !(1.0..=1_114_111.0).contains(&n) {
        return Err(CellError::Value);
    }
    char::from_u32(n as u32).map(|c| Value::Text(c.to_string())).ok_or(CellError::NA)
});

func!(unicode(cx, a) -> f64 { cx.text(&a[0])?.chars().next().map(|c| c as u32 as f64).ok_or(CellError::Value) });

/// The first character of a separator argument.
fn separator(cx: &mut Ctx, a: &[Expr], i: usize, default: char) -> Result<char, CellError> {
    match arg(a, i) {
        None => Ok(default),
        Some(e) => cx.text(e)?.chars().next().ok_or(CellError::Value),
    }
}

func!(numbervalue(cx, a) -> f64 {
    let text = cx.text(&a[0])?;
    let dec = separator(cx, a, 1, '.')?;
    let group = separator(cx, a, 2, ',')?;
    if dec == group {
        return Err(CellError::Value);
    }
    let mut s: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if s.is_empty() {
        return Ok(0.0);
    }
    let mut percents = 0;
    while let Some(rest) = s.strip_suffix('%') {
        percents += 1;
        s = rest.to_string();
    }
    let dec_at = s.find(dec);
    if s.matches(dec).count() > 1 || dec_at.is_some_and(|d| s[d..].contains(group)) {
        return Err(CellError::Value);
    }
    let plain: String = s.chars().filter(|&c| c != group).map(|c| if c == dec { '.' } else { c }).collect();
    if plain.is_empty() || plain.contains(|c: char| c.is_alphabetic() && c != 'e' && c != 'E') {
        return Err(CellError::Value);
    }
    plain.parse::<f64>().map(|x| x / 100f64.powi(percents)).map_err(|_| CellError::Value)
});

/// A number rounded to `decimals` places (to tens, hundreds for a negative
/// count) and written with that many decimals, grouped by thousands when
/// `commas`, without its sign.
fn digits(x: f64, decimals: i32, commas: bool) -> String {
    let r = round_half_away(x, decimals).abs();
    let s = format!("{:.*}", decimals.max(0) as usize, r);
    let (int, frac) = s.split_once('.').map_or((s.as_str(), None), |(i, f)| (i, Some(f)));
    let mut grouped = String::new();
    for (i, ch) in int.chars().enumerate() {
        if commas && i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    match frac {
        Some(f) => format!("{grouped}.{f}"),
        None => grouped,
    }
}

/// FIXED's and DOLLAR's decimals: whole, at most 127.
fn decimals_arg(cx: &mut Ctx, a: &[Expr]) -> Result<i32, CellError> {
    let d = cx.num_or(a, 1, 2.0)?.trunc();
    if d > 127.0 {
        return Err(CellError::Value);
    }
    Ok(d.max(-127.0) as i32)
}

func!(fixed(cx, a) -> Value {
    let x = cx.num(&a[0])?;
    let d = decimals_arg(cx, a)?;
    let no_commas = flag(cx, a, 2, false)?;
    let neg = round_half_away(x, d) < 0.0;
    Ok(Value::Text(format!("{}{}", if neg { "-" } else { "" }, digits(x, d, !no_commas))))
});

func!(dollar(cx, a) -> Value {
    let x = cx.num(&a[0])?;
    let d = decimals_arg(cx, a)?;
    let body = format!("${}", digits(x, d, true));
    Ok(Value::Text(if round_half_away(x, d) < 0.0 { format!("({body})") } else { body }))
});

/// A value as ARRAYTOTEXT and VALUETOTEXT write it; strict puts text in
/// quotes.
fn value_text(v: &Value, strict: bool) -> String {
    match v {
        Value::Text(t) if strict => format!("\"{}\"", t.replace('"', "\"\"")),
        Value::Text(t) => t.clone(),
        Value::Number(n) => number_text(*n),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Error(e) => e.as_str().into(),
        Value::Empty => String::new(),
    }
}

fn format_arg(cx: &mut Ctx, a: &[Expr]) -> Result<bool, CellError> {
    let f = cx.num_or(a, 1, 0.0)?.trunc();
    if f != 0.0 && f != 1.0 {
        return Err(CellError::Value);
    }
    Ok(f == 1.0)
}

func!(arraytotext(cx, a) -> Value {
    let arr = array_arg(cx, &a[0])?;
    let strict = format_arg(cx, a)?;
    let rows: Vec<String> = arr
        .data
        .chunks(arr.cols.max(1))
        .map(|row| row.iter().map(|v| value_text(v, strict)).collect::<Vec<_>>().join(if strict { "," } else { ", " }))
        .collect();
    Ok(Value::Text(if strict { format!("{{{}}}", rows.join(";")) } else { rows.join(", ") }))
});

func!(valuetotext(cx, a) -> Value {
    let v = cx.value(&a[0]);
    let strict = format_arg(cx, a)?;
    Ok(Value::Text(value_text(&v, strict)))
});

/// This module's functions: (name, implementation, fewest arguments, most
/// arguments, volatile), sorted by name.
pub(crate) const TABLE: &[Entry] = &[
    ("ARRAYTOTEXT", arraytotext, 1, 2, false),
    ("CLEAN", clean, 1, 1, false),
    ("DOLLAR", dollar, 1, 2, false),
    ("FIXED", fixed, 1, 3, false),
    ("NUMBERVALUE", numbervalue, 1, 3, false),
    ("TEXTAFTER", textafter, 2, 6, false),
    ("TEXTBEFORE", textbefore, 2, 6, false),
    ("TEXTSPLIT", textsplit, 2, 6, false),
    ("UNICHAR", unichar, 1, 1, false),
    ("UNICODE", unicode, 1, 1, false),
    ("VALUETOTEXT", valuetotext, 1, 2, false),
];

#[cfg(test)]
mod tests {
    use super::super::stats::testing::{arr, err, num, text};
    use crate::value::CellError;

    const HOOD: &str = "\"Little red riding hood's red hood\"";

    #[test]
    fn before_and_after() {
        assert_eq!(text(&format!("TEXTBEFORE({HOOD},\"hood\")")), "Little red riding ");
        assert_eq!(err(&format!("TEXTBEFORE({HOOD},\"Red\")")), CellError::NA);
        assert_eq!(text(&format!("TEXTBEFORE({HOOD},\"Red\",,1)")), "Little ");
        assert_eq!(text(&format!("TEXTBEFORE({HOOD},\"red\",2)")), "Little red riding hood's ");
        assert_eq!(text(&format!("TEXTBEFORE({HOOD},\"red\",-2)")), "Little ");
        assert_eq!(text(&format!("TEXTBEFORE({HOOD},\"red\",-1)")), "Little red riding hood's ");
        assert_eq!(text(&format!("TEXTAFTER({HOOD},\"hood\")")), "'s red hood");
        assert_eq!(text(&format!("TEXTAFTER({HOOD},\"HOOD\",2,1)")), "");
        assert_eq!(text(&format!("TEXTAFTER({HOOD},{{\"riding\",\"red\"}})")), " riding hood's red hood");
        assert_eq!(err(&format!("TEXTAFTER({HOOD},\"basket\")")), CellError::NA);
        assert_eq!(text(&format!("TEXTAFTER({HOOD},\"basket\",,,,\"none\")")), "none");
        assert_eq!(text(&format!("TEXTBEFORE({HOOD},\"red\",3,,1)")), "Little red riding hood's red hood");
        assert_eq!(text(&format!("TEXTAFTER({HOOD},\"Little\",-2,,1)")), "Little red riding hood's red hood");
        assert_eq!(err(&format!("TEXTBEFORE({HOOD},\"red\",0)")), CellError::Value);
        assert_eq!(err("TEXTBEFORE(\"ab\",\"a\",3)"), CellError::Value);
        assert_eq!(text("TEXTBEFORE(\"abc\",\"\")"), "");
        assert_eq!(text("TEXTAFTER(\"abc\",\"\")"), "abc");
    }

    #[test]
    fn split() {
        assert_eq!(arr("TEXTSPLIT(\"Dakota Lennon Sanchez\",\" \")"), "{\"Dakota\",\"Lennon\",\"Sanchez\"}");
        assert_eq!(arr("TEXTSPLIT(\"1,2,3;4,5,6\",\",\",\";\")"), "{\"1\",\"2\",\"3\";\"4\",\"5\",\"6\"}");
        assert_eq!(arr("TEXTSPLIT(\"Do. Or do not. There is no try. -Anonymous\",,\".\")"), "{\"Do\";\" Or do not\";\" There is no try\";\" -Anonymous\"}");
        assert_eq!(arr("TEXTSPLIT(\"a,,b\",\",\")"), "{\"a\",\"\",\"b\"}");
        assert_eq!(arr("TEXTSPLIT(\"a,,b\",\",\",,TRUE)"), "{\"a\",\"b\"}");
        assert_eq!(arr("TEXTSPLIT(\"a,b;c\",\",\",\";\")"), "{\"a\",\"b\";\"c\",#N/A}");
        assert_eq!(arr("TEXTSPLIT(\"a,b;c\",\",\",\";\",,,\"-\")"), "{\"a\",\"b\";\"c\",\"-\"}");
        assert_eq!(arr("TEXTSPLIT(\"aXbxc\",\"x\",,,1)"), "{\"a\",\"b\",\"c\"}");
        assert_eq!(arr("TEXTSPLIT(\"a-b c\",{\"-\",\" \"})"), "{\"a\",\"b\",\"c\"}");
        assert_eq!(err("TEXTSPLIT(\"abc\",\"\")"), CellError::Value);
    }

    #[test]
    fn small_text_functions() {
        assert_eq!(text("CLEAN(CHAR(9)&\"Monthly report\"&CHAR(10))"), "Monthly report");
        assert_eq!(text("UNICHAR(66)"), "B");
        assert_eq!(text("UNICHAR(32)"), " ");
        assert_eq!(err("UNICHAR(0)"), CellError::Value);
        assert_eq!(err("UNICHAR(55296)"), CellError::NA);
        assert_eq!(num("UNICODE(\"B\")"), 66.0);
        assert_eq!(num("UNICODE(\" \")"), 32.0);
        assert_eq!(err("UNICODE(\"\")"), CellError::Value);
        assert_eq!(num("NUMBERVALUE(\"2.500,27\",\",\",\".\")"), 2500.27);
        assert_eq!(num("NUMBERVALUE(\"3.5%\")"), 0.035);
        assert_eq!(num("NUMBERVALUE(\"9%%\")"), 0.0009);
        assert_eq!(num("NUMBERVALUE(\" 1 234 \")"), 1234.0);
        assert_eq!(num("NUMBERVALUE(\"\")"), 0.0);
        assert_eq!(num("NUMBERVALUE(\"-1,000.5\")"), -1000.5);
        assert_eq!(err("NUMBERVALUE(\"1.2.3\")"), CellError::Value);
        assert_eq!(err("NUMBERVALUE(\"1.000,5\")"), CellError::Value);
        assert_eq!(err("NUMBERVALUE(\"1\",\".\",\".\")"), CellError::Value);
        assert_eq!(text("FIXED(1234.567,1)"), "1,234.6");
        assert_eq!(text("FIXED(1234.567,-1)"), "1,230");
        assert_eq!(text("FIXED(-1234.567,-1,TRUE)"), "-1230");
        assert_eq!(text("FIXED(44.332)"), "44.33");
        assert_eq!(text("FIXED(1234567.891,2)"), "1,234,567.89");
        assert_eq!(text("FIXED(0.005)"), "0.01");
        assert_eq!(text("DOLLAR(1234.567,2)"), "$1,234.57");
        assert_eq!(text("DOLLAR(1234.567,-2)"), "$1,200");
        assert_eq!(text("DOLLAR(-1234.567,-2)"), "($1,200)");
        assert_eq!(text("DOLLAR(-0.123,4)"), "($0.1230)");
        assert_eq!(text("DOLLAR(99.888)"), "$99.89");
        assert_eq!(text("ARRAYTOTEXT({1,\"a\";TRUE,#N/A})"), "1, a, TRUE, #N/A");
        assert_eq!(text("ARRAYTOTEXT({1,\"a\";TRUE,#N/A},1)"), "{1,\"a\";TRUE,#N/A}");
        assert_eq!(err("ARRAYTOTEXT({1},2)"), CellError::Value);
        assert_eq!(text("VALUETOTEXT(\"a\",1)"), "\"a\"");
        assert_eq!(text("VALUETOTEXT(1.5)"), "1.5");
        assert_eq!(text("VALUETOTEXT(#N/A)"), "#N/A");
    }
}
