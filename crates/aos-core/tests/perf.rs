//! Size and speed: a million-row sheet with 100k formulas. The bounds are
//! generous (the test profile builds at opt-level 1); the timings are
//! printed for reading with `--nocapture`.

use std::time::{Duration, Instant};

use aos_core::{Book, CellRef, Range, Value};

const ROWS: u32 = 1_000_000;
const COLS: u32 = 100;
const BLOCK: u32 = ROWS / COLS;
const CHAIN: u32 = 50_000;
const WINDOWS: u32 = 49_990;

fn time<T>(label: &str, f: impl FnOnce() -> T) -> (T, Duration) {
    let t = Instant::now();
    let out = f();
    let d = t.elapsed();
    println!("{label}: {d:?}");
    (out, d)
}

/// 1,000,000 values spread over 1,000,000 rows and 100 columns (column c
/// holds rows c*10,000 to c*10,000+9,999), then 100,010 formulas: a 50,000
/// long chain, 49,990 sliding 10-row window sums, 20 sums over whole
/// million-row columns.
fn build() -> Book {
    let mut b = Book::new();
    for c in 0..COLS {
        let rows: Vec<Vec<String>> = (0..BLOCK).map(|r| vec![((r % 97) + c).to_string()]).collect();
        b.set_inputs(0, CellRef::new(c * BLOCK, c), &rows).unwrap();
    }
    // Column CW (100): a chain, each cell one more than the one above.
    let mut chain = vec![vec!["=A1".to_string()]];
    chain.extend((2..=CHAIN).map(|r| vec![format!("=CW{}+1", r - 1)]));
    b.set_inputs(0, CellRef::new(0, 100), &chain).unwrap();
    // Column CX (101): sliding window sums over column A.
    let windows: Vec<Vec<String>> = (1..=WINDOWS).map(|r| vec![format!("=SUM(A{r}:A{})", r + 9)]).collect();
    b.set_inputs(0, CellRef::new(0, 101), &windows).unwrap();
    // Column CY (102): whole-column totals.
    let totals: Vec<Vec<String>> = (0..20).map(|c| vec![format!("=SUM({}1:{}{ROWS})", aos_core::col_name(c), aos_core::col_name(c))]).collect();
    b.set_inputs(0, CellRef::new(0, 102), &totals).unwrap();
    b
}

fn num(b: &Book, row: u32, col: u32) -> f64 {
    match b.value(0, CellRef::new(row, col)) {
        Value::Number(n) => *n,
        v => panic!("{v:?}"),
    }
}

#[test]
fn million_rows_and_100k_formulas() {
    let (mut b, build_time) = time("build 1M values + 100k formulas", build);
    assert_eq!(b.sheet(0).cell_count(), (ROWS + CHAIN + WINDOWS + 20) as usize);
    assert_eq!(b.formula_count(), (CHAIN + WINDOWS + 20) as usize);
    assert_eq!(b.sheet(0).used_range(), Some(Range::new(CellRef::new(0, 0), CellRef::new(ROWS - 1, 102))));
    let a1 = num(&b, 0, 0);
    assert_eq!(num(&b, CHAIN - 1, 100), a1 + (CHAIN - 1) as f64);
    let expected_a: f64 = (0..BLOCK).map(|r| (r % 97) as f64).sum();
    assert_eq!(num(&b, 0, 102), expected_a);

    let (_, full) = time("full recalc", || b.recalc_all());

    // An edit inside the totals' ranges but away from the chain: one window
    // sum, one whole-column total.
    let (_, edit_range) = time("edit A5000, incremental", || b.set_input(0, CellRef::new(4999, 0), "1000").unwrap());
    assert_eq!(num(&b, 0, 102), expected_a - (4999 % 97) as f64 + 1000.0);
    assert_eq!(num(&b, 4999, 101), (4999..5009).map(|r| if r == 4999 { 1000.0 } else { (r % 97) as f64 }).sum::<f64>());

    // An edit nothing reads.
    let (_, edit_plain) = time("edit Z1, nothing depends", || b.set_input(0, CellRef::new(0, 25), "7").unwrap());

    // An edit at the head of the chain recalculates all 50,000 links.
    let (_, edit_chain) = time("edit A1, 50k chain", || b.set_input(0, CellRef::new(0, 0), "-1").unwrap());
    assert_eq!(num(&b, CHAIN - 1, 100), -1.0 + (CHAIN - 1) as f64);

    // Undo of a single edit on the big sheet is as cheap as the edit.
    let (_, undo) = time("undo A1", || b.undo());
    assert_eq!(num(&b, CHAIN - 1, 100), a1 + (CHAIN - 1) as f64);

    // Inserting a row rewrites every formula and recalculates.
    let (_, insert) = time("insert row 3", || b.insert_rows(0, 2, 1));
    assert_eq!(b.input_text(0, CellRef::new(3, 100)), "=CW2+1");
    assert_eq!(b.input_text(0, CellRef::new(4, 100)), "=CW4+1");

    assert!(build_time < Duration::from_secs(60), "build took {build_time:?}");
    assert!(edit_range < Duration::from_millis(50), "edit with range dependents took {edit_range:?}");
    assert!(edit_plain < Duration::from_millis(50), "plain edit took {edit_plain:?}");
    assert!(undo < Duration::from_millis(500), "undo took {undo:?}");
    assert!(edit_chain < Duration::from_millis(500), "chain edit took {edit_chain:?}");
    assert!(full < Duration::from_secs(10), "full recalc took {full:?}");
    assert!(insert < Duration::from_secs(20), "insert took {insert:?}");
}

#[test]
fn axis_lookups_on_a_million_rows() {
    let mut b = Book::new();
    for r in (0..ROWS).step_by(1000) {
        b.set_row_height(0, r, r, 30.0);
    }
    b.set_hidden(0, true, 500_000, 500_099, true);
    let rows = &b.sheet(0).rows;
    let t = Instant::now();
    let mut acc = 0u64;
    for i in 0..100_000u32 {
        let r = (i * 9973) % ROWS;
        let off = rows.offset(r);
        acc += rows.index_at(off + 1.0) as u64;
    }
    let d = t.elapsed();
    println!("200k axis lookups: {d:?}");
    assert!(acc > 0);
    assert!(d < Duration::from_millis(500), "{d:?}");
    assert_eq!(rows.offset(1001), 1001.0 * 20.0 + 2.0 * 10.0);
    assert_eq!(rows.index_at(rows.offset(500_000)), 500_100);
}
