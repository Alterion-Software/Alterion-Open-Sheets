//! Editing, recalculation, structure and undo, through the public API.

use aos_core::{Book, CellError, CellRef, Clear, FindOptions, HAlign, Range, Value};

fn at(a1: &str) -> CellRef {
    CellRef::parse(a1).unwrap()
}

fn rng(a1: &str) -> Range {
    Range::parse(a1).unwrap()
}

fn set(b: &mut Book, a1: &str, text: &str) {
    b.set_input(0, at(a1), text).unwrap_or_else(|e| panic!("{a1} {text}: {e}"));
}

fn val(b: &Book, a1: &str) -> Value {
    b.value(0, at(a1)).clone()
}

fn n(b: &Book, a1: &str) -> f64 {
    match val(b, a1) {
        Value::Number(x) => x,
        v => panic!("{a1} is {v:?}"),
    }
}

fn shown(b: &Book, a1: &str) -> String {
    b.view(0, at(a1)).text
}

fn input(b: &Book, a1: &str) -> String {
    b.input_text(0, at(a1))
}

/// Column A from row 1 down as shown text, up to the first blank.
fn column(b: &Book, col: &str) -> Vec<String> {
    (1..).map(|r| shown(b, &format!("{col}{r}"))).take_while(|s| !s.is_empty()).collect()
}

#[test]
fn typing_recognises_values_and_formats() {
    let mut b = Book::new();
    let cases: [(&str, Value, &str); 15] = [
        ("1,234.5", Value::Number(1234.5), "1,234.50"),
        ("12%", Value::Number(0.12), "12%"),
        ("$1,000", Value::Number(1000.0), "$1,000"),
        ("1.5E+3", Value::Number(1500.0), "1.50E+03"),
        ("3/5/2024", Value::Number(45356.0), "3/5/2024"),
        ("2024-03-05", Value::Number(45356.0), "3/5/2024"),
        ("5-Mar-2024", Value::Number(45356.0), "5-Mar-24"),
        ("13:30", Value::Number(0.5625), "13:30"),
        ("1:30 PM", Value::Number(0.5625), "1:30 PM"),
        ("'123", Value::Text("123".into()), "123"),
        ("TRUE", Value::Bool(true), "TRUE"),
        ("#N/A", Value::Error(CellError::NA), "#N/A"),
        ("(50)", Value::Number(-50.0), "-50"),
        ("hello", Value::Text("hello".into()), "hello"),
        ("1 1/2", Value::Number(1.5), "1 1/2"),
    ];
    for (i, (text, value, display)) in cases.iter().enumerate() {
        let a = format!("A{}", i + 1);
        set(&mut b, &a, text);
        assert_eq!(&val(&b, &a), value, "{text}");
        assert_eq!(shown(&b, &a), *display, "{text}");
    }
    // The text typed comes back the way Excel shows it in the formula bar.
    assert_eq!(input(&b, "A5"), "3/5/2024");
    assert_eq!(input(&b, "A2"), "12%");
    assert_eq!(input(&b, "A10"), "'123");
    // A formatted cell keeps its format when a plain number is typed.
    set(&mut b, "A2", "0.5");
    assert_eq!(shown(&b, "A2"), "50%");
    // Formulas are shown upper-cased, the way they will be saved.
    set(&mut b, "B1", "=sum(a1,a2)");
    assert_eq!(input(&b, "B1"), "=SUM(A1,A2)");
    // Typing nothing clears the value but keeps the format.
    set(&mut b, "A2", "");
    assert_eq!(val(&b, "A2"), Value::Empty);
    assert_eq!(b.style_at(0, at("A2")).num_fmt, "0%");
}

#[test]
fn incremental_recalc_follows_dependents() {
    let mut b = Book::new();
    set(&mut b, "A1", "1");
    set(&mut b, "A2", "=A1*2");
    set(&mut b, "A3", "=A2+A1");
    set(&mut b, "B1", "=SUM(A1:A100)");
    set(&mut b, "C1", "=SUM(A:A)");
    assert_eq!((n(&b, "A2"), n(&b, "A3"), n(&b, "B1"), n(&b, "C1")), (2.0, 3.0, 6.0, 6.0));
    set(&mut b, "A1", "10");
    assert_eq!((n(&b, "A2"), n(&b, "A3"), n(&b, "B1"), n(&b, "C1")), (20.0, 30.0, 60.0, 60.0));
    // A value appearing inside a referenced range dirties the range's readers.
    set(&mut b, "A50", "5");
    assert_eq!((n(&b, "B1"), n(&b, "C1")), (65.0, 65.0));
    set(&mut b, "A50", "");
    assert_eq!(n(&b, "B1"), 60.0);
    // Replacing a formula drops its old dependencies.
    set(&mut b, "A2", "=7");
    set(&mut b, "A1", "1");
    assert_eq!((n(&b, "A2"), n(&b, "A3")), (7.0, 8.0));
    // Other sheets and defined names are followed too.
    let s2 = b.add_sheet(1);
    b.set_input(s2, at("A1"), "=Sheet1!A3*10").unwrap();
    assert_eq!(b.value(s2, at("A1")), &Value::Number(80.0));
    set(&mut b, "A1", "2");
    assert_eq!(b.value(s2, at("A1")), &Value::Number(90.0));
    let g = b.generation();
    set(&mut b, "Z1", "x");
    assert!(b.generation() > g);
}

#[test]
fn cycles_are_reported_on_every_member() {
    let mut b = Book::new();
    set(&mut b, "A1", "=B1+1");
    set(&mut b, "B1", "=C1+1");
    set(&mut b, "C1", "=A1+1");
    set(&mut b, "D1", "=A1*2");
    set(&mut b, "E1", "=E1");
    for a in ["A1", "B1", "C1", "E1"] {
        assert_eq!(val(&b, a), Value::Error(CellError::Circular), "{a}");
    }
    assert_eq!(shown(&b, "A1"), "#CIRC!");
    // A cell that reads a cycle gets the error but is not part of it.
    assert_eq!(val(&b, "D1"), Value::Error(CellError::Circular));
    // Breaking the cycle recalculates everything in it.
    set(&mut b, "C1", "5");
    assert_eq!((n(&b, "A1"), n(&b, "B1"), n(&b, "D1")), (7.0, 6.0, 14.0));
    // A range that includes its own cell is circular, as in Excel.
    set(&mut b, "F5", "=SUM(F1:F10)");
    assert_eq!(val(&b, "F5"), Value::Error(CellError::Circular));
}

#[test]
fn volatile_functions_recalculate() {
    let mut b = Book::new();
    set(&mut b, "A1", "=RAND()");
    set(&mut b, "B1", "=A1+0");
    let first = n(&b, "A1");
    let mut changed = false;
    for i in 0..10 {
        set(&mut b, "C1", &i.to_string());
        if n(&b, "A1") != first {
            changed = true;
        }
        assert_eq!(n(&b, "B1"), n(&b, "A1"));
    }
    assert!(changed);
}

#[test]
fn inserting_and_deleting_rewrites_references() {
    let mut b = Book::new();
    for r in 1..=5 {
        set(&mut b, &format!("A{r}"), &r.to_string());
    }
    set(&mut b, "B1", "=SUM(A1:A5)");
    set(&mut b, "B2", "=A3*$A$4");
    set(&mut b, "B3", "=A5");
    let s2 = b.add_sheet(1);
    b.set_input(s2, at("A1"), "=Sheet1!A4").unwrap();
    b.define_name("Top", "Sheet1!$A$1:$A$2").unwrap();

    b.insert_rows(0, 2, 2);
    assert_eq!(input(&b, "B1"), "=SUM(A1:A7)");
    assert_eq!(input(&b, "B2"), "=A5*$A$6");
    assert_eq!(input(&b, "B5"), "=A7");
    assert_eq!(b.input_text(s2, at("A1")), "=Sheet1!A6");
    assert_eq!(b.names()[0].refers_to, "Sheet1!$A$1:$A$2");
    assert_eq!(n(&b, "B1"), 15.0);

    b.undo();
    assert_eq!(input(&b, "B3"), "=A5");
    assert_eq!(input(&b, "B1"), "=SUM(A1:A5)");
    b.redo();
    assert_eq!(input(&b, "B5"), "=A7");
    b.undo();

    // Deleting a referenced row gives #REF!; ranges shrink.
    b.delete_rows(0, 3, 1);
    assert_eq!(input(&b, "B1"), "=SUM(A1:A4)");
    assert_eq!(input(&b, "B2"), "=A3*#REF!");
    assert_eq!(val(&b, "B2"), Value::Error(CellError::Ref));
    assert_eq!(input(&b, "B3"), "=A4");
    assert_eq!(n(&b, "B1"), 11.0);
    b.undo();
    assert_eq!(input(&b, "B2"), "=A3*$A$4");
    assert_eq!(n(&b, "B2"), 12.0);

    // Columns behave the same way.
    b.insert_cols(0, 0, 1);
    assert_eq!(input(&b, "C1"), "=SUM(B1:B5)");
    b.delete_cols(0, 0, 1);
    assert_eq!(input(&b, "B1"), "=SUM(A1:A5)");
    b.delete_cols(0, 0, 1);
    assert_eq!(input(&b, "A1"), "=SUM(#REF!)");
}

#[test]
fn structure_moves_sizes_merges_and_formats() {
    let mut b = Book::new();
    b.set_row_height(0, 4, 4, 40.0);
    b.merge(0, rng("A6:B7"));
    b.set_freeze(0, Some(at("A3")));
    b.insert_rows(0, 1, 2);
    let s = b.sheet(0);
    assert_eq!(s.rows.size(6), 40.0);
    assert_eq!(s.merges, vec![rng("A8:B9")]);
    assert_eq!(s.freeze, Some(at("A5")));
    b.undo();
    let s = b.sheet(0);
    assert_eq!(s.rows.size(4), 40.0);
    assert_eq!(s.merges, vec![rng("A6:B7")]);
    assert_eq!(s.freeze, Some(at("A3")));
}

#[test]
fn undo_and_redo() {
    let mut b = Book::new();
    assert!(!b.can_undo());
    set(&mut b, "A1", "1");
    set(&mut b, "A2", "=A1+1");
    set(&mut b, "A1", "5");
    assert_eq!(n(&b, "A2"), 6.0);
    b.undo();
    assert_eq!(n(&b, "A2"), 2.0);
    b.undo();
    assert_eq!(val(&b, "A2"), Value::Empty);
    assert!(b.can_redo());
    b.redo();
    b.redo();
    assert_eq!(n(&b, "A2"), 6.0);
    assert!(!b.can_redo());
    // A new edit drops the redo stack.
    b.undo();
    set(&mut b, "B1", "x");
    assert!(!b.can_redo());
    // Styles, sizes and sheets are undoable.
    b.apply_style(0, &[rng("A1:B2")], &|s| s.bold = true);
    assert!(b.style_at(0, at("B2")).bold);
    b.undo();
    assert!(!b.style_at(0, at("B2")).bold);
    b.set_col_width(0, 2, 2, 120.0);
    b.undo();
    assert_eq!(b.sheet(0).cols.size(2), 64.0);
    let i = b.add_sheet(1);
    b.rename_sheet(i, "Extra").unwrap();
    assert!(b.delete_sheet(i));
    assert_eq!(b.sheets().len(), 1);
    b.undo();
    assert_eq!(b.sheet(1).name, "Extra");
    b.undo();
    b.undo();
    assert_eq!(b.sheets().len(), 1);
    assert!(!b.delete_sheet(0));
}

#[test]
fn sheet_operations_rewrite_formulas() {
    let mut b = Book::new();
    let s2 = b.add_sheet(1);
    assert_eq!(b.sheet(s2).name, "Sheet2");
    b.set_input(s2, at("A1"), "7").unwrap();
    set(&mut b, "A1", "=Sheet2!A1*2");
    b.rename_sheet(s2, "Data Sheet").unwrap();
    assert_eq!(input(&b, "A1"), "='Data Sheet'!A1*2");
    assert_eq!(n(&b, "A1"), 14.0);
    assert!(b.rename_sheet(s2, "sheet1").is_err());
    assert!(b.rename_sheet(s2, "bad/name").is_err());
    b.move_sheet(1, 0);
    assert_eq!(b.sheet(0).name, "Data Sheet");
    assert_eq!(b.value(1, at("A1")), &Value::Number(14.0));
    b.delete_sheet(0);
    assert_eq!(b.input_text(0, at("A1")), "=#REF!*2");
    assert_eq!(b.value(0, at("A1")), &Value::Error(CellError::Ref));
    b.undo();
    assert_eq!(b.input_text(1, at("A1")), "='Data Sheet'!A1*2");
}

#[test]
fn fill_continues_series() {
    let mut b = Book::new();
    set(&mut b, "A1", "1");
    set(&mut b, "A2", "3");
    b.fill(0, rng("A1:A2"), rng("A1:A5"));
    assert_eq!(column(&b, "A"), ["1", "3", "5", "7", "9"]);
    set(&mut b, "B1", "Mon");
    b.fill(0, rng("B1"), rng("B1:B4"));
    assert_eq!(column(&b, "B"), ["Mon", "Tue", "Wed", "Thu"]);
    set(&mut b, "C1", "Item 9");
    b.fill(0, rng("C1"), rng("C1:C3"));
    assert_eq!(column(&b, "C"), ["Item 9", "Item 10", "Item 11"]);
    set(&mut b, "D1", "January");
    b.fill(0, rng("D1"), rng("D1:D3"));
    assert_eq!(column(&b, "D"), ["January", "February", "March"]);
    set(&mut b, "E1", "3/5/2024");
    b.fill(0, rng("E1"), rng("E1:E3"));
    assert_eq!(column(&b, "E"), ["3/5/2024", "3/6/2024", "3/7/2024"]);
    set(&mut b, "F1", "=A1*$A$1");
    b.fill(0, rng("F1"), rng("F1:F3"));
    assert_eq!(input(&b, "F3"), "=A3*$A$1");
    assert_eq!(n(&b, "F3"), 5.0);
    set(&mut b, "G1", "7");
    b.fill(0, rng("G1"), rng("G1:I1"));
    assert_eq!(shown(&b, "I1"), "7");
    // Filling upwards continues the series backwards.
    set(&mut b, "H5", "10");
    set(&mut b, "H6", "20");
    b.fill(0, rng("H5:H6"), rng("H3:H6"));
    assert_eq!(n(&b, "H3"), -10.0);
    b.undo();
    assert_eq!(val(&b, "H3"), Value::Empty);
}

#[test]
fn clipboard() {
    let mut b = Book::new();
    set(&mut b, "A1", "1");
    set(&mut b, "A2", "=A1+1");
    set(&mut b, "B1", "a\tb");
    b.apply_style(0, &[rng("A2")], &|s| s.bold = true);
    let clip = b.copy(0, rng("A1:B2"));
    assert_eq!(clip.tsv, "1\t\"a\tb\"\r\n2\t\r\n");
    b.paste(0, at("D5"), &clip);
    assert_eq!(input(&b, "D6"), "=D5+1");
    assert_eq!(n(&b, "D6"), 2.0);
    assert!(b.style_at(0, at("D6")).bold);
    b.paste_text(0, at("F1"), "x\t2\r\n\"multi\nline\"\t=1+1\r\n");
    assert_eq!(val(&b, "F2"), Value::Text("multi\nline".into()));
    assert_eq!(n(&b, "G1"), 2.0);
    assert_eq!(n(&b, "G2"), 2.0);
    // Cut and paste moves the cells and keeps references pointing at them.
    set(&mut b, "J1", "=A1+A2");
    b.cut_paste(0, rng("A1:A2"), at("A11"));
    assert_eq!(val(&b, "A1"), Value::Empty);
    assert_eq!(input(&b, "A12"), "=A11+1");
    assert_eq!(input(&b, "J1"), "=A11+A12");
    assert_eq!(n(&b, "J1"), 3.0);
    b.undo();
    assert_eq!(input(&b, "J1"), "=A1+A2");
    assert_eq!(n(&b, "A1"), 1.0);
}

#[test]
fn sorting() {
    let mut b = Book::new();
    let rows = [["Name", "Score"], ["bob", "3"], ["Alice", "10"], ["carol", ""], ["dave", "x"], ["Eve", "3"]];
    let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
    b.set_inputs(0, at("A1"), &rows).unwrap();
    set(&mut b, "C2", "=B2*2");
    b.sort(0, rng("A1:C6"), &[(1, true)], true);
    assert_eq!(column(&b, "A"), ["Name", "bob", "Eve", "Alice", "dave", "carol"]);
    // A formula moved by a sort points at its own row's cells.
    assert_eq!(input(&b, "C2"), "=B2*2");
    b.sort(0, rng("A1:C6"), &[(1, false)], true);
    assert_eq!(column(&b, "A"), ["Name", "dave", "Alice", "bob", "Eve", "carol"]);
    b.sort(0, rng("A1:C6"), &[(0, true)], true);
    assert_eq!(column(&b, "A"), ["Name", "Alice", "bob", "carol", "dave", "Eve"]);
    b.undo();
    assert_eq!(column(&b, "A"), ["Name", "dave", "Alice", "bob", "Eve", "carol"]);
}

#[test]
fn autofilter() {
    let mut b = Book::new();
    let rows = [["Fruit", "Qty"], ["apple", "1"], ["pear", "2"], ["apple", "3"], ["", "4"]];
    let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
    b.set_inputs(0, at("A1"), &rows).unwrap();
    b.set_filter(0, Some(rng("A1:B5")));
    assert_eq!(b.filter_values(0, 0), ["apple", "pear", ""]);
    b.apply_filter(0, 0, Some(vec!["apple".into()]));
    let hidden: Vec<u32> = (0..6).filter(|&r| b.sheet(0).rows.is_hidden(r)).collect();
    assert_eq!(hidden, [2, 4]);
    b.apply_filter(0, 0, None);
    assert!((0..6).all(|r| !b.sheet(0).rows.is_hidden(r)));
    b.apply_filter(0, 1, Some(vec!["4".into()]));
    b.set_filter(0, None);
    assert!(b.sheet(0).filter.is_none());
    assert!((0..6).all(|r| !b.sheet(0).rows.is_hidden(r)));
}

#[test]
fn find_and_replace() {
    let mut b = Book::new();
    set(&mut b, "A1", "Apple pie");
    set(&mut b, "B2", "apple");
    set(&mut b, "C3", "=LEN(\"apple\")");
    let s2 = b.add_sheet(1);
    b.set_input(s2, at("A1"), "APPLE").unwrap();
    let o = FindOptions::default();
    assert_eq!(b.find(0, "apple", &o), [(0, at("A1")), (0, at("B2"))]);
    let o = FindOptions { in_formulas: true, ..Default::default() };
    assert_eq!(b.find(0, "apple", &o).len(), 3);
    let o = FindOptions { match_case: true, whole_cell: true, all_sheets: true, ..Default::default() };
    assert_eq!(b.find(0, "apple", &o), [(0, at("B2"))]);
    let o = FindOptions { all_sheets: true, ..Default::default() };
    assert_eq!(b.find(0, "apple", &o).len(), 3);
    assert_eq!(b.find(0, "a*le", &FindOptions { whole_cell: true, ..Default::default() }), [(0, at("B2"))]);
    assert_eq!(b.replace_all(0, "apple", "pear", &FindOptions::default()), 2);
    assert_eq!(shown(&b, "A1"), "pear pie");
    assert_eq!(shown(&b, "B2"), "pear");
    b.undo();
    assert_eq!(shown(&b, "A1"), "Apple pie");
}

#[test]
fn autosum_picks_the_run_above_or_left() {
    let mut b = Book::new();
    for (a, v) in [("A1", "Qty"), ("A2", "1"), ("A3", "2"), ("A4", "3"), ("C2", "5"), ("D2", "6")] {
        set(&mut b, a, v);
    }
    assert_eq!(b.autosum(0, rng("A5"), "SUM"), Some(at("A5")));
    assert_eq!(input(&b, "A5"), "=SUM(A2:A4)");
    assert_eq!(n(&b, "A5"), 6.0);
    assert_eq!(b.autosum(0, rng("E2"), "SUM"), Some(at("E2")));
    assert_eq!(input(&b, "E2"), "=SUM(C2:D2)");
    assert_eq!(b.autosum(0, rng("G9"), "SUM"), None);
    // A selected block gets a total under each column with numbers.
    for (a, v) in [("H1", "1"), ("H2", "2"), ("I1", "3"), ("I2", "4")] {
        set(&mut b, a, v);
    }
    assert_eq!(b.autosum(0, rng("H1:I2"), "AVERAGE"), Some(at("I3")));
    assert_eq!(input(&b, "H3"), "=AVERAGE(H1:H2)");
    assert_eq!(n(&b, "I3"), 3.5);
}

#[test]
fn clearing_and_styling() {
    let mut b = Book::new();
    set(&mut b, "A1", "5");
    b.apply_style(0, &[rng("A1")], &|s| {
        s.italic = true;
        s.h_align = HAlign::Center;
    });
    b.clear(0, &[rng("A1")], Clear::Contents);
    assert_eq!(val(&b, "A1"), Value::Empty);
    assert!(b.style_at(0, at("A1")).italic);
    set(&mut b, "A1", "5");
    b.clear(0, &[rng("A1")], Clear::Formats);
    assert!(!b.style_at(0, at("A1")).italic);
    assert_eq!(n(&b, "A1"), 5.0);
    b.clear(0, &[rng("A1")], Clear::All);
    assert_eq!(b.sheet(0).cell_count(), 0);
    // Styling a whole column does not create a million cells.
    b.apply_style(0, &[rng("C:C")], &|s| s.bold = true);
    assert!(b.style_at(0, at("C999999")).bold);
    assert_eq!(b.sheet(0).cell_count(), 0);
    b.undo();
    assert!(!b.style_at(0, at("C5")).bold);
    // A number in a red-negative format shows its colour.
    set(&mut b, "D1", "-3");
    b.apply_style(0, &[rng("D1")], &|s| s.num_fmt = "0;[Red]-0".into());
    assert_eq!(b.view(0, at("D1")).color, Some(0xFF0000));
    assert_eq!(b.view(0, at("D1")).align, HAlign::Right);
}

#[test]
fn merges_and_panes() {
    let mut b = Book::new();
    set(&mut b, "A1", "keep");
    set(&mut b, "B1", "lose");
    b.merge(0, rng("A1:B2"));
    assert_eq!(val(&b, "B1"), Value::Empty);
    assert_eq!(b.sheet(0).merge_at(at("B2")), Some(rng("A1:B2")));
    b.unmerge(0, rng("A1"));
    assert!(b.sheet(0).merges.is_empty());
    b.undo();
    b.undo();
    assert_eq!(val(&b, "B1"), Value::Text("lose".into()));
    b.set_freeze(0, Some(at("B2")));
    assert_eq!(b.sheet(0).freeze, Some(at("B2")));
    b.set_gridlines(0, false);
    assert!(!b.sheet(0).show_gridlines);
    b.set_hidden(0, false, 3, 4, true);
    assert!(b.sheet(0).cols.is_hidden(4));
    assert_eq!(b.sheet(0).cols.offset(5), 3.0 * 64.0);
}

#[test]
fn errors_propagate_and_ref_errors_show() {
    let mut b = Book::new();
    set(&mut b, "A1", "=1/0");
    set(&mut b, "A2", "=A1+1");
    set(&mut b, "A3", "=IFERROR(A2,0)");
    assert_eq!(val(&b, "A2"), Value::Error(CellError::Div0));
    assert_eq!(n(&b, "A3"), 0.0);
    set(&mut b, "A4", "=INDEX(A1:A3,5)");
    assert_eq!(shown(&b, "A4"), "#REF!");
}

// ---------------------------------------------------------------------------
// The hooks the Excel parity work packages build on (P0)

#[test]
fn a_transaction_is_one_undo_step_and_sees_its_own_results() {
    let mut b = Book::new();
    b.transaction(|b| {
        set(b, "A1", "2");
        set(b, "B1", "=A1*3");
        // The second edit already sees the first one's result.
        assert_eq!(b.value(0, at("B1")), &Value::Number(6.0));
        b.edit_meta(0, |m| m.print.header = "&CPage &P".into());
    });
    assert_eq!(b.sheet(0).print.header, "&CPage &P");
    assert!(b.undo());
    assert_eq!(val(&b, "A1"), Value::Empty);
    assert_eq!(val(&b, "B1"), Value::Empty);
    assert_eq!(b.sheet(0).print.header, "");
    assert!(!b.can_undo(), "all of it was one step");
    assert!(b.redo());
    assert_eq!(val(&b, "B1"), Value::Number(6.0));
    assert_eq!(b.sheet(0).print.header, "&CPage &P");
}

#[test]
fn sheet_and_book_parts_are_undone_like_everything_else() {
    let mut b = Book::new();
    b.edit_meta(0, |m| m.tables.tables.push(aos_core::table::Table { name: "Table1".into(), range: rng("A1:B4"), ..Default::default() }));
    b.edit_parts(|p| p.protection = Some(aos_core::protect::WorkbookProtection::default()));
    assert_eq!(b.sheet(0).tables.tables.len(), 1);
    assert!(b.parts().protection.is_some());
    assert!(b.undo());
    assert!(b.parts().protection.is_none());
    assert!(b.undo());
    assert!(b.sheet(0).tables.tables.is_empty());
    // A change that changes nothing is not a step.
    b.edit_meta(0, |_| {});
    b.edit_parts(|_| {});
    assert!(!b.can_undo());
}

#[test]
fn cells_put_as_given_are_one_step_and_recalculate() {
    let mut b = Book::new();
    set(&mut b, "B1", "=A1+1");
    let cell = aos_core::Cell { value: Value::Number(4.0), ..Default::default() };
    b.edit_cells(0, vec![(at("A1"), Some(cell))]);
    assert_eq!(val(&b, "B1"), Value::Number(5.0));
    assert!(b.undo());
    assert_eq!(val(&b, "B1"), Value::Number(1.0));
}

// ------------------------------------------------------------ spilling

#[test]
fn array_results_spill_and_are_read_by_other_formulas() {
    let mut b = Book::new();
    set(&mut b, "A1", "=SEQUENCE(3)");
    assert_eq!(val(&b, "A1"), Value::Number(1.0));
    assert_eq!(val(&b, "A3"), Value::Number(3.0));
    set(&mut b, "C1", "=SUM(A1:A3)");
    assert_eq!(val(&b, "C1"), Value::Number(6.0));
    // A bigger result spills further, and what reads it follows.
    set(&mut b, "A1", "=SEQUENCE(4)");
    assert_eq!(val(&b, "A4"), Value::Number(4.0));
    set(&mut b, "C2", "=SUM(A1:A4)");
    assert_eq!(val(&b, "C2"), Value::Number(10.0));
}

#[test]
fn a_blocked_spill_shows_spill_and_recovers() {
    let mut b = Book::new();
    set(&mut b, "A3", "x");
    set(&mut b, "A1", "=SEQUENCE(3)");
    assert_eq!(val(&b, "A1"), Value::Error(CellError::Spill));
    assert_eq!(val(&b, "A2"), Value::Empty);
    b.clear(0, &[Range::parse("A3").unwrap()], Clear::Contents);
    assert_eq!(val(&b, "A1"), Value::Number(1.0));
    assert_eq!(val(&b, "A3"), Value::Number(3.0));
    // Typing into the spill blocks it; undo lets it spill again.
    set(&mut b, "A2", "7");
    assert_eq!(val(&b, "A1"), Value::Error(CellError::Spill));
    assert_eq!(val(&b, "A3"), Value::Empty);
    b.undo();
    assert_eq!(val(&b, "A2"), Value::Number(2.0));
    assert_eq!(val(&b, "A1"), Value::Number(1.0));
}

#[test]
fn spills_follow_inserted_rows_and_deleted_formulas() {
    let mut b = Book::new();
    set(&mut b, "B2", "=SEQUENCE(2,2)");
    b.insert_rows(0, 0, 1);
    assert_eq!(val(&b, "B3"), Value::Number(1.0));
    assert_eq!(val(&b, "C4"), Value::Number(4.0));
    assert_eq!(val(&b, "C5"), Value::Empty);
    b.clear(0, &[Range::parse("B3").unwrap()], Clear::All);
    assert_eq!(val(&b, "C4"), Value::Empty, "the spill goes with its formula");
}

#[test]
fn a_plain_range_spills_like_excel_365() {
    let mut b = Book::new();
    set(&mut b, "A1", "1");
    set(&mut b, "A2", "2");
    set(&mut b, "B1", "=A1:A2");
    assert_eq!(val(&b, "B2"), Value::Number(2.0));
    set(&mut b, "A2", "5");
    assert_eq!(val(&b, "B2"), Value::Number(5.0));
}

// ------------------------------------------------------------ calculation options

#[test]
fn manual_calculation_waits_for_calculate_now() {
    let mut b = Book::new();
    set(&mut b, "A1", "1");
    set(&mut b, "B1", "=A1*10");
    b.set_calc_options(aos_core::CalcOptions { manual: true, ..Default::default() });
    set(&mut b, "A1", "2");
    assert_eq!(val(&b, "B1"), Value::Number(10.0), "not yet");
    assert!(b.needs_calc());
    b.recalc_all();
    assert_eq!(val(&b, "B1"), Value::Number(20.0));
    assert!(!b.needs_calc());
    set(&mut b, "A1", "3");
    b.set_calc_options(aos_core::CalcOptions::default());
    assert_eq!(val(&b, "B1"), Value::Number(30.0), "back to automatic catches up");
}

#[test]
fn iterative_calculation_settles_a_circle() {
    let mut b = Book::new();
    b.set_calc_options(aos_core::CalcOptions { iterate: true, max_iterations: 100, max_change: 0.0001, ..Default::default() });
    // A1 = 1 + A1 / 2 settles at 2.
    set(&mut b, "A1", "=1+A1/2");
    match val(&b, "A1") {
        Value::Number(n) => assert!((n - 2.0).abs() < 0.001, "{n}"),
        v => panic!("{v:?}"),
    }
    let opts = b.calc_options();
    assert!(opts.iterate && !opts.manual);
}
