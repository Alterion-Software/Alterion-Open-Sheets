//! Delimited text. Reading types each field the way Excel does when it opens
//! a .csv (numbers, dates, percentages and formulas are recognised); writing
//! saves the active sheet's shown text, as Excel's CSV save does.

use encoding_rs::{Encoding, GBK, SHIFT_JIS, UTF_16BE, UTF_16LE, WINDOWS_1252};

use crate::addr::CellRef;
use crate::book::{Book, valid_sheet_name};
use crate::edit::{parse_delimited, tsv_field};
use crate::input::{self, Entry};
use crate::sheet::{Cell, Sheet};
use crate::style::Style;
use crate::value::Value;

/// Bytes to text, the way Excel opens a .csv: by its byte order mark (UTF-8
/// or UTF-16), else as UTF-16 without a mark when every other byte is zero,
/// else as UTF-8 when the bytes are valid UTF-8, else in the legacy code
/// page the text reads as: Shift_JIS (Japanese, recognised by its
/// full-width kana), GBK (Chinese), and otherwise Windows-1252, which is
/// what Excel writes for plain "CSV" in the West. Korean EUC-KR is not
/// recognised: nearly every EUC-KR byte sequence is also valid GBK, and
/// telling them apart needs a statistical detector.
pub(crate) fn decode(bytes: &[u8]) -> String {
    if let Some((enc, bom)) = Encoding::for_bom(bytes) {
        return enc.decode_without_bom_handling(&bytes[bom..]).0.into_owned();
    }
    let zeros = |odd: bool| bytes.len() >= 4 && bytes.iter().skip(usize::from(odd)).step_by(2).take(64).all(|&b| b == 0);
    if zeros(true) {
        return UTF_16LE.decode_without_bom_handling(bytes).0.into_owned();
    }
    if zeros(false) {
        return UTF_16BE.decode_without_bom_handling(bytes).0.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let reads = |enc: &'static Encoding, script: fn(char) -> bool| {
        enc.decode_without_bom_handling_and_without_replacement(bytes).filter(|t| t.chars().any(script)).map(|t| t.into_owned())
    };
    let kana = |c: char| matches!(c, '\u{3040}'..='\u{30FF}');
    let han = |c: char| matches!(c, '\u{4E00}'..='\u{9FFF}');
    reads(SHIFT_JIS, kana)
        .or_else(|| reads(GBK, han))
        .unwrap_or_else(|| WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned())
}

/// Guess a .csv file's delimiter from its first lines: the one of comma,
/// semicolon and tab that appears most often outside quotes. Files saved
/// where the decimal separator is a comma use semicolons.
pub(crate) fn sniff(text: &str) -> char {
    let mut counts = [0usize; 3];
    let mut quoted = false;
    let mut lines = 0;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => counts[0] += 1,
            ';' if !quoted => counts[1] += 1,
            '\t' if !quoted => counts[2] += 1,
            '\n' if !quoted => {
                lines += 1;
                if lines >= 20 {
                    break;
                }
            }
            _ => {}
        }
    }
    let best = (0..3).max_by_key(|&i| (counts[i], 3 - i)).unwrap_or(0);
    if counts[best] == 0 { ',' } else { [',', ';', '\t'][best] }
}

/// Build a one-sheet book from delimited text.
pub(crate) fn read_text(text: &str, delim: char, sheet_name: &str) -> Book {
    let mut book = Book::empty();
    let name: String = sheet_name.chars().take(31).collect();
    let name = if valid_sheet_name(&name).is_ok() { name } else { "Sheet1".to_string() };
    let mut sheet = Sheet::new(&name);
    for (r, row) in parse_delimited(text, delim).into_iter().enumerate() {
        for (c, field) in row.into_iter().enumerate() {
            let Some(at) = CellRef::new(0, 0).offset(r as i64, c as i64) else { continue };
            let cell = match input::parse_entry(&field, false) {
                Entry::Clear => continue,
                Entry::Formula(src) if crate::formula::check(&src).is_ok() => Cell { formula: Some(src), ..Cell::default() },
                Entry::Formula(_) => Cell { value: Value::Text(field), ..Cell::default() },
                Entry::Value(value, fmt) => {
                    let style = fmt.map(|f| book.styles.intern(Style { num_fmt: f.to_string(), ..Style::default() })).unwrap_or_default();
                    Cell { value, formula: None, style, rich: None }
                }
            };
            sheet.put(at, Some(cell));
        }
    }
    book.sheets.push(sheet);
    book.recalc_all();
    book.clear_history();
    book
}

/// The shown text of a sheet as delimited text with CRLF line ends.
pub(crate) fn write_text(book: &Book, sheet: usize, delim: char) -> String {
    let s = book.sheet(sheet);
    let Some(used) = s.used_range() else { return String::new() };
    let mut out = String::new();
    // Excel writes from A1, so leading empty rows and columns are kept.
    for r in 0..=used.end.row {
        let fields: Vec<String> = (0..=used.end.col).map(|c| tsv_field(&book.view(sheet, CellRef::new(r, c)).text, delim)).collect();
        out.push_str(&fields.join(&delim.to_string()));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffing_and_decoding() {
        assert_eq!(sniff("a;b;c\n1;2,5;3\n"), ';');
        assert_eq!(sniff("a,b,c\n\"x;y\",2,3\n"), ',');
        assert_eq!(sniff("a\tb\n"), '\t');
        assert_eq!(sniff("single"), ',');
        assert_eq!(decode(&[0xEF, 0xBB, 0xBF, b'h', b'i']), "hi");
        assert_eq!(decode(&[0x80, b'5']), "\u{20AC}5");
        assert_eq!(decode(&[0xFF, 0xFE, b'a', 0, b'b', 0]), "ab");
        assert_eq!(decode(&[b'a', 0, b'b', 0]), "ab");
        assert_eq!(decode(b"caf\xE9,1\r\n"), "caf\u{E9},1\r\n");
    }

    #[test]
    fn legacy_east_asian_code_pages() {
        // "名前,カナ" in Shift_JIS, as Excel on Japanese Windows saves "CSV".
        let (sjis, _, _) = SHIFT_JIS.encode("名前,カナ\r\n東京,トウキョウ\r\n");
        assert_eq!(decode(&sjis), "名前,カナ\r\n東京,トウキョウ\r\n");
        let (chinese, _, _) = GBK.encode("名称,北京\r\n");
        assert_eq!(decode(&chinese), "名称,北京\r\n");
        let b = read_text(&decode(&sjis), ',', "data");
        assert_eq!(b.sheet(0).value(CellRef::new(1, 1)), &Value::Text("トウキョウ".into()));
    }

    #[test]
    fn typed_fields() {
        let b = read_text("Name,Amount,When\nTea,\"1,234.50\",3/5/2024\nTotal,=SUM(B2:B2),50%\n", ',', "data");
        let s = b.sheet(0);
        assert_eq!(s.name, "data");
        assert_eq!(s.value(CellRef::new(1, 1)), &Value::Number(1234.5));
        assert_eq!(s.value(CellRef::new(1, 2)), &Value::Number(45356.0));
        assert_eq!(s.value(CellRef::new(2, 1)), &Value::Number(1234.5));
        assert_eq!(b.view(0, CellRef::new(2, 2)).text, "50%");
        assert_eq!(write_text(&b, 0, ','), "Name,Amount,When\r\nTea,\"1,234.50\",3/5/2024\r\nTotal,1234.5,50%\r\n");
    }
}
