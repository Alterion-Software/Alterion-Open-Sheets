//! The data tools: AutoFilter criteria, multi-key sort, Remove Duplicates,
//! Text to Columns, and the filter's .xlsx round trip.

use std::io::{Read, Write};
use std::path::PathBuf;

use aos_core::data::{
    ColumnFilter, ColumnKind, Condition, DateOrder, Dynamic, Op, SortKey, SortOn, SortState, Split, patch_xlsx,
};
use aos_core::{Book, CellRef, FileFormat, Range, Value, open, save};

fn at(a1: &str) -> CellRef {
    CellRef::parse(a1).unwrap()
}

fn rng(a1: &str) -> Range {
    Range::parse(a1).unwrap()
}

fn book(rows: &[&[&str]]) -> Book {
    let mut b = Book::new();
    let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
    b.set_inputs(0, at("A1"), &rows).unwrap();
    b
}

fn text(b: &Book, a1: &str) -> String {
    b.view(0, at(a1)).text
}

fn column(b: &Book, col: &str, rows: std::ops::RangeInclusive<u32>) -> Vec<String> {
    rows.map(|r| text(b, &format!("{col}{r}"))).collect()
}

fn hidden(b: &Book) -> Vec<u32> {
    b.sheet(0).rows.hidden().map(|r| r + 1).collect()
}

/// Region, sales, and a date in A1:C7.
fn sales() -> Book {
    let mut b = book(&[
        &["Region", "Sales", "Name"],
        &["North", "10", "apple"],
        &["South", "40", "Banana"],
        &["East", "25", "cherry"],
        &["North", "5", "apricot"],
        &["West", "", "Avocado"],
        &["South", "30", "grape"],
    ]);
    b.set_filter(0, Some(rng("A1:C7")));
    b
}

#[test]
fn a_value_list_hides_rows_and_undo_brings_them_back() {
    let mut b = sales();
    b.filter_column(0, 0, Some(vec!["North".into()]), None);
    assert_eq!(hidden(&b), vec![3, 4, 6, 7]);
    assert_eq!(b.filter_count(0), Some((2, 6)));
    assert!(b.filtering(0));
    b.undo();
    assert!(hidden(&b).is_empty());
    b.redo();
    assert_eq!(hidden(&b), vec![3, 4, 6, 7]);
}

#[test]
fn blanks_are_an_entry_of_the_value_list() {
    let mut b = sales();
    assert_eq!(b.filter_choices(0, 1), vec!["5", "10", "25", "30", "40", ""]);
    b.filter_column(0, 1, Some(vec![String::new()]), None);
    assert_eq!(b.filter_count(0), Some((1, 6)));
}

#[test]
fn choices_follow_the_other_columns_filters() {
    let mut b = sales();
    b.filter_column(0, 0, Some(vec!["South".into()]), None);
    assert_eq!(b.filter_choices(0, 2), vec!["Banana", "grape"]);
    assert_eq!(b.filter_choices(0, 0), vec!["East", "North", "South", "West"]);
}

#[test]
fn custom_filters_compare_numbers_and_match_wildcards() {
    let mut b = sales();
    let between = ColumnFilter::Custom {
        and: true,
        conditions: vec![Condition::new(Op::GreaterOrEqual, "10"), Condition::new(Op::LessOrEqual, "30")],
    };
    b.filter_column(0, 1, None, Some(between));
    assert_eq!(b.filter_count(0), Some((3, 6)));
    let begins = ColumnFilter::Custom { and: false, conditions: vec![Condition::new(Op::Equal, "a*")] };
    b.filter_column(0, 1, None, None);
    b.filter_column(0, 2, None, Some(begins));
    // Case does not matter: apple, apricot, Avocado.
    assert_eq!(b.filter_count(0), Some((3, 6)));
    let contains_or = ColumnFilter::Custom {
        and: false,
        conditions: vec![Condition::new(Op::Equal, "*an*"), Condition::new(Op::Equal, "grape")],
    };
    b.filter_column(0, 2, None, Some(contains_or));
    assert_eq!(hidden(&b), vec![2, 4, 5, 6]);
    let not_contains = ColumnFilter::Custom { and: true, conditions: vec![Condition::new(Op::NotEqual, "*p*")] };
    b.filter_column(0, 2, None, Some(not_contains));
    assert_eq!(column(&b, "C", 2..=7).iter().filter(|t| !t.contains('p')).count(), 3);
    assert_eq!(b.filter_count(0), Some((3, 6)));
}

#[test]
fn top_ten_and_averages() {
    let mut b = sales();
    b.filter_column(0, 1, None, Some(ColumnFilter::Top10 { top: true, percent: false, value: 2.0 }));
    assert_eq!(hidden(&b), vec![2, 4, 5, 6]);
    b.filter_column(0, 1, None, Some(ColumnFilter::Top10 { top: false, percent: true, value: 40.0 }));
    // Two of the five numbers: 5 and 10.
    assert_eq!(hidden(&b), vec![3, 4, 6, 7]);
    b.filter_column(0, 1, None, Some(ColumnFilter::Dynamic(Dynamic::AboveAverage)));
    // The average of 10, 40, 25, 5, 30 is 22.
    assert_eq!(hidden(&b), vec![2, 5, 6]);
    b.filter_column(0, 1, None, Some(ColumnFilter::Dynamic(Dynamic::BelowAverage)));
    assert_eq!(hidden(&b), vec![3, 4, 6, 7]);
}

#[test]
fn dates_filter_by_period() {
    let mut b = book(&[&["When"], &["1/15/2024"], &["2/3/2024"], &["5/20/2023"], &["11/2/2024"]]);
    b.set_filter(0, Some(rng("A1:A5")));
    b.filter_column(0, 0, None, Some(ColumnFilter::Dynamic(Dynamic::Month(2))));
    assert_eq!(hidden(&b), vec![2, 4, 5]);
    b.filter_column(0, 0, None, Some(ColumnFilter::Dynamic(Dynamic::Quarter(2))));
    assert_eq!(hidden(&b), vec![2, 3, 5]);
    let before = ColumnFilter::Custom { and: true, conditions: vec![Condition::new(Op::Less, "1/1/2024")] };
    b.filter_column(0, 0, None, Some(before));
    assert_eq!(hidden(&b), vec![2, 3, 5]);
    // A date written today is in Today, This Week, This Month and This Year.
    let today = chrono::Local::now().date_naive();
    b.set_input(0, at("A2"), &today.format("%m/%d/%Y").to_string()).unwrap();
    for d in [Dynamic::Today, Dynamic::ThisWeek, Dynamic::ThisMonth, Dynamic::ThisQuarter, Dynamic::ThisYear, Dynamic::YearToDate] {
        b.filter_column(0, 0, None, Some(ColumnFilter::Dynamic(d)));
        assert!(!b.sheet(0).rows.is_hidden(1), "{d:?}");
    }
    for d in [Dynamic::Yesterday, Dynamic::Tomorrow, Dynamic::LastWeek, Dynamic::NextYear] {
        b.filter_column(0, 0, None, Some(ColumnFilter::Dynamic(d)));
        assert!(b.sheet(0).rows.is_hidden(1), "{d:?}");
    }
}

#[test]
fn filter_by_colour_and_clear() {
    let mut b = sales();
    b.apply_style(0, &[rng("A3:A4")], &|s| s.fill = Some(0xFFFF00));
    b.apply_style(0, &[rng("C2")], &|s| s.color = Some(0xFF0000));
    assert_eq!(b.column_colours(0, 0, 1..=6, false), vec![None, Some(0xFFFF00)]);
    b.filter_column(0, 0, None, Some(ColumnFilter::Color { font: false, color: Some(0xFFFF00) }));
    assert_eq!(hidden(&b), vec![2, 5, 6, 7]);
    b.filter_column(0, 2, None, Some(ColumnFilter::Color { font: true, color: Some(0xFF0000) }));
    assert_eq!(b.filter_count(0), Some((0, 6)));
    b.clear_filters(0);
    assert!(hidden(&b).is_empty());
    assert!(!b.filtering(0));
    assert!(b.sheet(0).filter.is_some());
}

#[test]
fn reapply_takes_in_changed_data() {
    let mut b = sales();
    b.filter_column(0, 0, Some(vec!["North".into()]), None);
    b.set_input(0, at("A3"), "North").unwrap();
    assert_eq!(b.filter_count(0), Some((2, 6)));
    b.reapply_filter(0);
    assert_eq!(b.filter_count(0), Some((3, 6)));
}

#[test]
fn several_sort_levels() {
    let mut b = book(&[
        &["Region", "Sales"],
        &["North", "10"],
        &["South", "40"],
        &["North", "50"],
        &["South", "5"],
        &["East", "7"],
    ]);
    let state = SortState {
        range: rng("A2:B6"),
        columns: false,
        case_sensitive: false,
        keys: vec![SortKey::values(0, false), SortKey::values(1, true)],
    };
    b.sort_by_keys(0, &state);
    assert_eq!(column(&b, "A", 2..=6), vec!["East", "North", "North", "South", "South"]);
    assert_eq!(column(&b, "B", 2..=6), vec!["7", "50", "10", "40", "5"]);
    b.undo();
    assert_eq!(column(&b, "B", 2..=6), vec!["10", "40", "50", "5", "7"]);
}

#[test]
fn custom_lists_and_case() {
    let mut b = book(&[&["Wed"], &["Mon"], &["Sun"], &["Fri"]]);
    let list = aos_core::data::CUSTOM_LISTS[0].iter().map(|s| s.to_string()).collect();
    let key = SortKey { list: Some(list), ..SortKey::values(0, false) };
    b.sort_by_keys(0, &SortState { range: rng("A1:A4"), columns: false, case_sensitive: false, keys: vec![key] });
    assert_eq!(column(&b, "A", 1..=4), vec!["Sun", "Mon", "Wed", "Fri"]);

    let mut b = book(&[&["B"], &["a"], &["A"], &["b"]]);
    let state = SortState { range: rng("A1:A4"), columns: false, case_sensitive: true, keys: vec![SortKey::values(0, false)] };
    b.sort_by_keys(0, &state);
    assert_eq!(column(&b, "A", 1..=4), vec!["a", "A", "b", "B"]);
}

#[test]
fn left_to_right_and_by_colour() {
    let mut b = book(&[&["3", "1", "2"], &["c", "a", "b"]]);
    let state = SortState { range: rng("A1:C2"), columns: true, case_sensitive: false, keys: vec![SortKey::values(0, false)] };
    b.sort_by_keys(0, &state);
    assert_eq!(column(&b, "A", 1..=2), vec!["1", "a"]);
    assert_eq!(text(&b, "C2"), "c");

    let mut b = book(&[&["x"], &["y"], &["z"]]);
    b.apply_style(0, &[rng("A3")], &|s| s.fill = Some(0x00FF00));
    let key = SortKey { on: SortOn::CellColor(Some(0x00FF00)), ..SortKey::values(0, false) };
    b.sort_by_keys(0, &SortState { range: rng("A1:A3"), columns: false, case_sensitive: false, keys: vec![key] });
    assert_eq!(column(&b, "A", 1..=3), vec!["z", "x", "y"]);
}

#[test]
fn sorting_a_filtered_range_moves_only_shown_rows_and_keeps_the_sort() {
    let mut b = sales();
    b.filter_column(0, 0, Some(vec!["North".into(), "South".into()]), None);
    let state = SortState { range: rng("A2:C7"), columns: false, case_sensitive: false, keys: vec![SortKey::values(1, true)] };
    b.sort_by_keys(0, &state);
    // East (row 4) and West (row 6) stay where they were.
    assert_eq!(column(&b, "A", 2..=7), vec!["South", "South", "East", "North", "West", "North"]);
    assert_eq!(column(&b, "B", 2..=7), vec!["40", "30", "25", "10", "", "5"]);
    assert_eq!(b.sheet(0).filter.as_ref().and_then(|f| f.sort.clone()), Some(state));
}

#[test]
fn formulas_follow_their_rows_when_sorted() {
    let mut b = book(&[&["2", "=A1*10"], &["1", "=A2*10"]]);
    let state = SortState { range: rng("A1:B2"), columns: false, case_sensitive: false, keys: vec![SortKey::values(0, false)] };
    b.sort_by_keys(0, &state);
    assert_eq!(column(&b, "B", 1..=2), vec!["10", "20"]);
}

#[test]
fn remove_duplicates_closes_up_inside_the_range() {
    let mut b = book(&[
        &["Name", "City", "Outside"],
        &["Ann", "Oslo", "o1"],
        &["Bob", "Rome", "o2"],
        &["ann", "OSLO", "o3"],
        &["Ann", "Rome", "o4"],
    ]);
    let (removed, left) = b.remove_duplicates(0, rng("A1:B5"), &[0, 1], true);
    assert_eq!((removed, left), (1, 3));
    assert_eq!(column(&b, "A", 2..=5), vec!["Ann", "Bob", "Ann", ""]);
    assert_eq!(column(&b, "B", 2..=5), vec!["Oslo", "Rome", "Rome", ""]);
    assert_eq!(column(&b, "C", 2..=5), vec!["o1", "o2", "o3", "o4"]);
    let (removed, left) = b.remove_duplicates(0, rng("A1:B4"), &[0], true);
    assert_eq!((removed, left), (1, 2));
    b.undo();
    assert_eq!(text(&b, "A4"), "Ann");
}

#[test]
fn splitting_text() {
    let comma = Split::Delimited { delimiters: vec![','], consecutive_as_one: false, qualifier: Some('"') };
    assert_eq!(comma.split("a,\"b,c\",,d"), vec!["a", "b,c", "", "d"]);
    assert_eq!(comma.split("\"say \"\"hi\"\"\",x"), vec!["say \"hi\"", "x"]);
    let spaces = Split::Delimited { delimiters: vec![' '], consecutive_as_one: true, qualifier: None };
    assert_eq!(spaces.split("a   b c"), vec!["a", "b", "c"]);
    let fixed = Split::Fixed { breaks: vec![3, 5] };
    assert_eq!(fixed.split("abcdefgh"), vec!["abc", "de", "fgh"]);
    assert_eq!(DateOrder::Dmy.parse("31/12/99", false), Some((1999, 12, 31)));
    assert_eq!(DateOrder::Ymd.parse("2024-02-30", false), None);
    assert_eq!(DateOrder::Mdy.parse("2/29/24", false), Some((2024, 2, 29)));
}

#[test]
fn text_to_columns_reads_each_column_as_asked() {
    let mut b = book(&[&["007;31/12/2024;x;5"], &["010;01/02/2023;y;6"]]);
    let split = Split::Delimited { delimiters: vec![';'], consecutive_as_one: false, qualifier: None };
    let kinds = [ColumnKind::Text, ColumnKind::Date(DateOrder::Dmy), ColumnKind::Skip];
    b.text_to_columns(0, rng("A1:A2"), &split, &kinds, at("A1")).unwrap();
    assert_eq!(b.value(0, at("A1")), &Value::Text("007".into()));
    assert_eq!(b.style_at(0, at("A1")).format_code(), "@");
    assert!(matches!(b.value(0, at("B2")), Value::Number(_)));
    assert_eq!(text(&b, "B1"), "12/31/2024");
    // The third column is skipped, so the fourth lands in C.
    assert_eq!(b.value(0, at("C1")), &Value::Number(5.0));
    b.undo();
    assert_eq!(text(&b, "A1"), "007;31/12/2024;x;5");
    assert!(b.text_to_columns(0, rng("A1:B2"), &split, &kinds, at("A1")).is_err());
}

/// A fresh directory under the system temp dir for one test.
fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("aos-core-data-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Save, put the filter in with `patch_xlsx` (as the writer does once it
/// calls it), and open again.
fn round_trip(b: &Book, name: &str) -> Book {
    let path = dir(name).join("f.xlsx");
    save(b, &path, FileFormat::Xlsx, 0).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mut files = Vec::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut data = Vec::new();
        f.read_to_end(&mut data).unwrap();
        files.push((f.name().unwrap().to_string(), data));
    }
    patch_xlsx(b, &mut files).unwrap();
    let mut out = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    for (name, data) in files {
        out.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(&data).unwrap();
    }
    out.finish().unwrap();
    open(&path).unwrap()
}

#[test]
fn every_kind_of_filter_and_the_sort_round_trip_through_xlsx() {
    let mut b = book(&[
        &["A", "B", "C", "D", "E", "F"],
        &["x", "1", "p", "1/5/2024", "q", "r"],
        &["y", "2", "s", "2/5/2024", "t", "u"],
        &["", "3", "v", "3/5/2024", "w", "z"],
    ]);
    b.apply_style(0, &[rng("E2")], &|s| s.fill = Some(0x92D050));
    b.apply_style(0, &[rng("F2")], &|s| s.color = Some(0xC00000));
    b.set_filter(0, Some(rng("A1:F4")));
    let filters = [
        (1, ColumnFilter::Custom { and: true, conditions: vec![Condition::new(Op::Greater, "0"), Condition::new(Op::NotEqual, "9")] }),
        (2, ColumnFilter::Top10 { top: false, percent: true, value: 50.0 }),
        (3, ColumnFilter::Dynamic(Dynamic::Month(1))),
        (4, ColumnFilter::Color { font: false, color: Some(0x92D050) }),
        (5, ColumnFilter::Color { font: true, color: Some(0xC00000) }),
    ];
    for (col, f) in filters.clone() {
        b.filter_column(0, col, None, Some(f));
    }
    b.filter_column(0, 0, Some(vec!["x".into(), String::new()]), None);
    let state = SortState {
        range: rng("A2:F4"),
        columns: false,
        case_sensitive: true,
        keys: vec![
            SortKey { list: Some(vec!["y".into(), "x".into()]), ..SortKey::values(0, true) },
            SortKey { on: SortOn::CellColor(Some(0x92D050)), ..SortKey::values(4, false) },
            SortKey { on: SortOn::FontColor(Some(0xC00000)), ..SortKey::values(5, true) },
        ],
    };
    b.edit_meta(0, |m| {
        if let Some(f) = m.filter.as_mut() {
            f.sort = Some(state.clone());
        }
    });
    let back = round_trip(&b, "filters");
    let f = back.sheet(0).filter.clone().unwrap();
    let mine = b.sheet(0).filter.clone().unwrap();
    assert_eq!(f.range, mine.range);
    assert_eq!(f.keep, mine.keep);
    assert_eq!(f.criteria, mine.criteria);
    assert_eq!(f.sort, Some(state));
    assert_eq!(hidden(&back), hidden(&b));
}

#[test]
fn a_filter_with_nothing_chosen_writes_only_its_range() {
    let b = sales();
    assert!(!aos_core::data::wants_patch(&b));
    let back = round_trip(&b, "plain");
    assert_eq!(back.sheet(0).filter.as_ref().map(|f| f.range), Some(rng("A1:C7")));
    assert!(back.sheet(0).filter.as_ref().is_some_and(|f| f.keep.is_empty() && f.criteria.is_empty()));
}

// ------------------------------------------------- notes follow their cells

mod notes_follow {
    use aos_core::notes::Note;
    use aos_core::{Book, CellRef, Clear, Range};

    fn c(a1: &str) -> CellRef {
        Range::parse(a1).unwrap().start
    }

    fn book_with_note() -> Book {
        let mut b = Book::new();
        for (i, v) in ["3", "1", "2"].iter().enumerate() {
            b.set_input(0, CellRef::new(i as u32, 0), v).unwrap();
        }
        b.set_note(0, c("A1"), Some(Note::new("Ann", "three")));
        b
    }

    #[test]
    fn a_cut_carries_the_note() {
        let mut b = book_with_note();
        b.cut_paste(0, Range::parse("A1").unwrap(), c("C5"));
        assert!(b.note(0, c("A1")).is_none());
        assert_eq!(b.note(0, c("C5")).map(|n| n.text.as_str()), Some("three"));
        b.undo();
        assert!(b.note(0, c("A1")).is_some(), "undo puts it back");
    }

    #[test]
    fn a_sort_carries_the_note() {
        let mut b = book_with_note();
        b.sort(0, Range::parse("A1:A3").unwrap(), &[(0, true)], false);
        assert_eq!(b.note(0, c("A3")).map(|n| n.text.as_str()), Some("three"), "3 sorts last and its note goes with it");
        assert!(b.note(0, c("A1")).is_none());
    }

    #[test]
    fn fill_copies_and_clear_all_removes() {
        let mut b = book_with_note();
        b.fill(0, Range::parse("A1").unwrap(), Range::parse("A1:A2").unwrap());
        assert!(b.note(0, c("A2")).is_some());
        b.clear(0, &[Range::parse("A1:A2").unwrap()], Clear::All);
        assert!(b.note(0, c("A1")).is_none() && b.note(0, c("A2")).is_none());
    }
}
