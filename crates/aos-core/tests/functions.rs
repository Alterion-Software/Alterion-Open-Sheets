//! Functions and operators against results Excel gives.

use aos_core::{Book, CellError, CellRef, Value};

fn at(a1: &str) -> CellRef {
    CellRef::parse(a1).unwrap()
}

/// A book with some data to point formulas at:
/// A1:A5 = 1..5, B1:B5 = apple, banana, cherry, apple, (blank)
/// C1:C5 = 10, 20, "30" (text), TRUE, 50
/// D1:D4 = sorted keys 10, 20, 30, 40 and E1:E4 = a, b, c, d.
fn data() -> Book {
    let mut b = Book::new();
    let rows: [&[&str]; 5] = [
        &["1", "apple", "10", "10", "a"],
        &["2", "banana", "20", "20", "b"],
        &["3", "cherry", "'30", "30", "c"],
        &["4", "apple", "TRUE", "40", "d"],
        &["5", "", "50", "", ""],
    ];
    let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
    b.set_inputs(0, at("A1"), &rows).unwrap();
    b
}

fn ev_in(b: &mut Book, src: &str) -> Value {
    let c = at("Z100");
    b.set_input(0, c, &format!("={src}")).unwrap_or_else(|e| panic!("{src}: {e}"));
    b.value(0, c).clone()
}

fn ev(src: &str) -> Value {
    ev_in(&mut data(), src)
}

fn num(src: &str) -> f64 {
    match ev(src) {
        Value::Number(n) => n,
        v => panic!("{src} gave {v:?}"),
    }
}

fn text(src: &str) -> String {
    match ev(src) {
        Value::Text(t) => t,
        v => panic!("{src} gave {v:?}"),
    }
}

fn err(src: &str) -> CellError {
    match ev(src) {
        Value::Error(e) => e,
        v => panic!("{src} gave {v:?}"),
    }
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn operators_and_precedence() {
    assert_eq!(num("1+2*3"), 7.0);
    assert_eq!(num("(1+2)*3"), 9.0);
    assert_eq!(num("-2^2"), 4.0);
    assert_eq!(num("2^3^2"), 64.0);
    assert_eq!(num("10%"), 0.1);
    assert_eq!(num("50%*4"), 2.0);
    assert_eq!(num("2*-3"), -6.0);
    assert_eq!(text("1+1&\"x\""), "2x");
    assert_eq!(ev("1+1=2"), Value::Bool(true));
    assert_eq!(ev("\"a\"<\"B\""), Value::Bool(true));
    assert_eq!(ev("\"abc\"=\"ABC\""), Value::Bool(true));
    assert_eq!(ev("1<\"a\""), Value::Bool(true));
    assert_eq!(ev("\"z\"<TRUE"), Value::Bool(true));
    assert_eq!(ev("0.1+0.2=0.3"), Value::Bool(true));
    assert_eq!(num("\"3\"+1"), 4.0);
    assert_eq!(num("TRUE+TRUE"), 2.0);
    assert_eq!(num("Y1+1"), 1.0);
    assert_eq!(err("\"x\"+1"), CellError::Value);
    assert_eq!(err("1/0"), CellError::Div0);
    assert_eq!(err("#N/A+1"), CellError::NA);
    assert_eq!(text("\"say \"\"hi\"\"\""), "say \"hi\"");
    assert_eq!(text("A1&B1"), "1apple");
    assert_eq!(num("sum(a1:a5)"), 15.0);
}

#[test]
fn parse_errors_are_refused() {
    let mut b = Book::new();
    assert!(b.set_input(0, at("A1"), "=1+").is_err());
    assert!(b.set_input(0, at("A1"), "=SUM(1,2").is_err());
    assert!(b.set_input(0, at("A1"), "=IF()").is_err());
    assert!(b.set_input(0, at("A1"), "=1+)").is_err());
    assert_eq!(b.value(0, at("A1")), &Value::Empty);
    // Unknown functions are not syntax errors; they give #NAME?.
    b.set_input(0, at("A1"), "=NOSUCH(1)").unwrap();
    assert_eq!(b.value(0, at("A1")), &Value::Error(CellError::Name));
    b.set_input(0, at("A2"), "=undefined_name+1").unwrap();
    assert_eq!(b.value(0, at("A2")), &Value::Error(CellError::Name));
}

#[test]
fn aggregates() {
    assert_eq!(num("SUM(A1:A5)"), 15.0);
    // Text and booleans in a range are ignored; typed directly they count.
    assert_eq!(num("SUM(C1:C5)"), 80.0);
    assert_eq!(num("SUM(\"3\",TRUE,1)"), 5.0);
    assert_eq!(err("SUM(\"x\")"), CellError::Value);
    assert_eq!(num("AVERAGE(A1:A5)"), 3.0);
    assert_eq!(err("AVERAGE(B1:B5)"), CellError::Div0);
    assert_eq!(num("MIN(A1:A5,-1)"), -1.0);
    assert_eq!(num("MAX(C1:C5)"), 50.0);
    assert_eq!(num("MAX(B1:B5)"), 0.0);
    assert_eq!(num("COUNT(A1:C5)"), 8.0);
    assert_eq!(num("COUNTA(A1:C5)"), 14.0);
    assert_eq!(num("COUNTBLANK(A1:C5)"), 1.0);
    assert_eq!(num("PRODUCT(A1:A5)"), 120.0);
    assert_eq!(num("SUMPRODUCT(A1:A4,D1:D4)"), 300.0);
    assert_eq!(num("MEDIAN(A1:A4)"), 2.5);
    assert_eq!(num("LARGE(A1:A5,2)"), 4.0);
    assert_eq!(num("SMALL(A1:A5,2)"), 2.0);
    assert_eq!(err("LARGE(A1:A5,9)"), CellError::Num);
    assert_eq!(num("RANK(4,A1:A5)"), 2.0);
    assert_eq!(num("RANK(4,A1:A5,1)"), 4.0);
    assert!(close(num("STDEV(A1:A5)"), 1.5811388300841898, 1e-12));
    assert_eq!(num("VAR(A1:A5)"), 2.5);
    assert_eq!(num("VAR.P(A1:A5)"), 2.0);
    assert!(close(num("STDEV.P(A1:A5)"), 2f64.sqrt(), 1e-12));
    assert_eq!(err("STDEV(1)"), CellError::Div0);
    assert_eq!(num("SUM(A:A)"), 15.0);
    assert_eq!(num("SUM(1:1)"), 21.0);
}

#[test]
fn conditional_aggregates() {
    assert_eq!(num("SUMIF(A1:A5,\">2\")"), 12.0);
    assert_eq!(num("SUMIF(B1:B5,\"apple\",A1:A5)"), 5.0);
    assert_eq!(num("SUMIF(B1:B5,\"a*\",A1:A5)"), 5.0);
    assert_eq!(num("SUMIF(B1:B5,\"?????\",A1:A5)"), 5.0);
    assert_eq!(num("SUMIF(B1:B5,\"<>apple\",A1:A5)"), 10.0);
    assert_eq!(num("SUMIF(B1:B5,\"\",A1:A5)"), 5.0);
    assert_eq!(num("SUMIF(B1:B5,\"=\",A1:A5)"), 5.0);
    assert_eq!(num("COUNTIF(B1:B5,\"APPLE\")"), 2.0);
    assert_eq!(num("COUNTIF(A1:A5,3)"), 1.0);
    assert_eq!(num("COUNTIF(A1:A5,\"<=3\")"), 3.0);
    assert_eq!(num("COUNTIF(C1:C5,\"30\")"), 1.0);
    assert_eq!(num("COUNTIF(B1:B5,\"*\")"), 4.0);
    assert_eq!(num("COUNTIFS(B1:B5,\"apple\",A1:A5,\">1\")"), 1.0);
    assert_eq!(num("SUMIFS(A1:A5,B1:B5,\"apple\",D1:D5,\">=10\")"), 5.0);
    assert_eq!(num("AVERAGEIF(A1:A5,\">1\")"), 3.5);
    assert_eq!(num("AVERAGEIFS(A1:A5,B1:B5,\"apple\")"), 2.5);
    assert_eq!(err("AVERAGEIF(A1:A5,\">10\")"), CellError::Div0);
    assert_eq!(num("COUNTIF(B1:B5,\"~*\")"), 0.0);
}

#[test]
fn logic_and_info() {
    assert_eq!(num("IF(A1=1,10,20)"), 10.0);
    assert_eq!(ev("IF(FALSE,1)"), Value::Bool(false));
    assert_eq!(num("IF(A2>5,1,IF(A2>1,2,3))"), 2.0);
    assert_eq!(text("IFS(A3>5,\"big\",A3>2,\"mid\",TRUE,\"small\")"), "mid");
    assert_eq!(err("IFS(FALSE,1)"), CellError::NA);
    assert_eq!(num("IFERROR(1/0,7)"), 7.0);
    assert_eq!(num("IFNA(NA(),8)"), 8.0);
    assert_eq!(err("IFNA(1/0,8)"), CellError::Div0);
    assert_eq!(ev("AND(TRUE,1,A1:A3)"), Value::Bool(true));
    assert_eq!(ev("OR(FALSE,0)"), Value::Bool(false));
    assert_eq!(ev("XOR(TRUE,TRUE,TRUE)"), Value::Bool(true));
    assert_eq!(ev("NOT(0)"), Value::Bool(true));
    assert_eq!(err("AND(\"x\")"), CellError::Value);
    assert_eq!(ev("ISBLANK(B5)"), Value::Bool(true));
    assert_eq!(ev("ISBLANK(A1)"), Value::Bool(false));
    assert_eq!(ev("ISNUMBER(C3)"), Value::Bool(false));
    assert_eq!(ev("ISTEXT(C3)"), Value::Bool(true));
    assert_eq!(ev("ISERROR(1/0)"), Value::Bool(true));
    assert_eq!(ev("ISNA(NA())"), Value::Bool(true));
    assert_eq!(ev("ISNA(1/0)"), Value::Bool(false));
    assert_eq!(err("NA()"), CellError::NA);
}

#[test]
fn maths() {
    assert_eq!(num("ROUND(2.5,0)"), 3.0);
    assert_eq!(num("ROUND(-2.5,0)"), -3.0);
    assert_eq!(num("ROUND(1.005,2)"), 1.01);
    assert_eq!(num("ROUND(1234.567,-2)"), 1200.0);
    assert_eq!(num("ROUNDUP(3.2,0)"), 4.0);
    assert_eq!(num("ROUNDUP(-3.2,0)"), -4.0);
    assert_eq!(num("ROUNDDOWN(3.9,0)"), 3.0);
    assert_eq!(num("ROUNDDOWN(-3.9,0)"), -3.0);
    assert_eq!(num("INT(-3.5)"), -4.0);
    assert_eq!(num("MOD(-3,2)"), 1.0);
    assert_eq!(num("MOD(3,-2)"), -1.0);
    assert_eq!(num("MOD(5.5,2)"), 1.5);
    assert_eq!(err("MOD(1,0)"), CellError::Div0);
    assert_eq!(num("ABS(-4)"), 4.0);
    assert_eq!(num("POWER(2,10)"), 1024.0);
    assert_eq!(num("SQRT(16)"), 4.0);
    assert_eq!(err("SQRT(-1)"), CellError::Num);
    assert_eq!(num("SIGN(-0.5)"), -1.0);
    assert!(close(num("PI()"), std::f64::consts::PI, 1e-15));
    assert!(close(num("LN(EXP(2))"), 2.0, 1e-12));
    assert_eq!(num("LOG(1000)"), 3.0);
    assert_eq!(num("LOG(8,2)"), 3.0);
    assert_eq!(num("LOG10(0.01)"), -2.0);
    assert_eq!(err("LN(0)"), CellError::Num);
    assert_eq!(num("CEILING(2.1,1)"), 3.0);
    assert_eq!(num("CEILING(-2.1,-1)"), -3.0);
    assert_eq!(num("CEILING(7,5)"), 10.0);
    assert_eq!(num("FLOOR(7,5)"), 5.0);
    assert_eq!(num("FLOOR(-2.1,-1)"), -2.0);
    assert_eq!(err("CEILING(2,-1)"), CellError::Num);
    assert_eq!(num("1/3*3"), 1.0);
    let mut b = data();
    for _ in 0..20 {
        let r = match ev_in(&mut b, "RAND()") {
            Value::Number(n) => n,
            v => panic!("{v:?}"),
        };
        assert!((0.0..1.0).contains(&r));
        let k = match ev_in(&mut b, "RANDBETWEEN(3,5)") {
            Value::Number(n) => n,
            v => panic!("{v:?}"),
        };
        assert!([3.0, 4.0, 5.0].contains(&k));
    }
}

#[test]
fn lookups() {
    assert_eq!(text("VLOOKUP(30,D1:E4,2,FALSE)"), "c");
    assert_eq!(text("VLOOKUP(35,D1:E4,2,TRUE)"), "c");
    assert_eq!(text("VLOOKUP(35,D1:E4,2)"), "c");
    assert_eq!(err("VLOOKUP(5,D1:E4,2)"), CellError::NA);
    assert_eq!(err("VLOOKUP(35,D1:E4,2,FALSE)"), CellError::NA);
    assert_eq!(err("VLOOKUP(30,D1:E4,3,FALSE)"), CellError::Ref);
    assert_eq!(num("VLOOKUP(\"BAN*\",B1:C5,2,FALSE)"), 20.0);
    assert_eq!(text("HLOOKUP(\"apple\",B1:C2,2,FALSE)"), "banana");
    assert_eq!(err("HLOOKUP(\"apple\",B1:C1,2,FALSE)"), CellError::Ref);
    assert_eq!(num("HLOOKUP(1,A1:A2,2,FALSE)"), 2.0);
    assert_eq!(text("XLOOKUP(20,D1:D4,E1:E4)"), "b");
    assert_eq!(text("XLOOKUP(25,D1:D4,E1:E4,\"none\")"), "none");
    assert_eq!(text("XLOOKUP(25,D1:D4,E1:E4,,-1)"), "b");
    assert_eq!(text("XLOOKUP(25,D1:D4,E1:E4,,1)"), "c");
    assert_eq!(num("XLOOKUP(\"apple\",B1:B5,A1:A5,,0,-1)"), 4.0);
    assert_eq!(num("XLOOKUP(\"ch*\",B1:B5,A1:A5,,2)"), 3.0);
    assert_eq!(err("XLOOKUP(99,D1:D4,E1:E4)"), CellError::NA);
    assert_eq!(num("MATCH(30,D1:D4,0)"), 3.0);
    assert_eq!(num("MATCH(35,D1:D4)"), 3.0);
    assert_eq!(num("MATCH(\"cherry\",B1:B5,0)"), 3.0);
    assert_eq!(err("MATCH(5,D1:D4,1)"), CellError::NA);
    assert_eq!(num("XMATCH(40,D1:D4)"), 4.0);
    assert_eq!(num("XMATCH(35,D1:D4,1)"), 4.0);
    assert_eq!(num("INDEX(A1:E5,2,4)"), 20.0);
    assert_eq!(num("SUM(INDEX(A1:E5,0,1))"), 15.0);
    assert_eq!(err("INDEX(A1:A5,9)"), CellError::Ref);
    assert_eq!(text("CHOOSE(2,\"x\",\"y\",\"z\")"), "y");
    assert_eq!(err("CHOOSE(4,1,2,3)"), CellError::Value);
    assert_eq!(num("ROW(C7)"), 7.0);
    assert_eq!(num("COLUMN(C7)"), 3.0);
    assert_eq!(num("ROW()"), 100.0);
    assert_eq!(num("COLUMN()"), 26.0);
    assert_eq!(num("ROWS(A1:C5)"), 5.0);
    assert_eq!(num("COLUMNS(A1:C5)"), 3.0);
    assert_eq!(num("SUM(OFFSET(A1,1,0,2,1))"), 5.0);
    assert_eq!(num("INDIRECT(\"A\"&3)"), 3.0);
    assert_eq!(err("INDIRECT(\"nope!!\")"), CellError::Ref);
}

#[test]
fn text_functions() {
    assert_eq!(num("LEN(\"hello\")"), 5.0);
    assert_eq!(text("LEFT(\"hello\",2)"), "he");
    assert_eq!(text("LEFT(\"hello\")"), "h");
    assert_eq!(text("RIGHT(\"hello\",3)"), "llo");
    assert_eq!(text("MID(\"hello\",2,3)"), "ell");
    assert_eq!(text("MID(\"hello\",9,3)"), "");
    assert_eq!(err("MID(\"hello\",0,3)"), CellError::Value);
    assert_eq!(text("UPPER(\"abc\")"), "ABC");
    assert_eq!(text("LOWER(\"ABC\")"), "abc");
    assert_eq!(text("PROPER(\"hello wORLD o'neil\")"), "Hello World O'Neil");
    assert_eq!(text("TRIM(\"  a   b  \")"), "a b");
    assert_eq!(text("CONCAT(A1:A3,\"x\")"), "123x");
    assert_eq!(text("CONCATENATE(\"a\",1,TRUE)"), "a1TRUE");
    assert_eq!(text("TEXTJOIN(\", \",TRUE,B1:B5)"), "apple, banana, cherry, apple");
    assert_eq!(text("TEXTJOIN(\"-\",FALSE,B4:B5)"), "apple-");
    assert_eq!(text("SUBSTITUTE(\"a-b-c\",\"-\",\"+\")"), "a+b+c");
    assert_eq!(text("SUBSTITUTE(\"a-b-c\",\"-\",\"+\",2)"), "a-b+c");
    assert_eq!(text("REPLACE(\"abcdef\",2,3,\"X\")"), "aXef");
    assert_eq!(text("REPT(\"ab\",3)"), "ababab");
    assert_eq!(num("FIND(\"l\",\"hello\")"), 3.0);
    assert_eq!(num("FIND(\"l\",\"hello\",4)"), 4.0);
    assert_eq!(err("FIND(\"L\",\"hello\")"), CellError::Value);
    assert_eq!(num("SEARCH(\"L\",\"hello\")"), 3.0);
    assert_eq!(num("SEARCH(\"l?o\",\"hello\")"), 3.0);
    assert_eq!(num("SEARCH(\"*o\",\"hello\")"), 1.0);
    assert_eq!(ev("EXACT(\"a\",\"A\")"), Value::Bool(false));
    assert_eq!(text("TEXT(1234.567,\"#,##0.00\")"), "1,234.57");
    assert_eq!(text("TEXT(DATE(2024,3,5),\"dddd, mmmm d, yyyy\")"), "Tuesday, March 5, 2024");
    assert_eq!(text("TEXT(0.25,\"0%\")"), "25%");
    assert_eq!(text("TEXT(\"abc\",\"@\")"), "abc");
    assert_eq!(num("VALUE(\"1,234.5\")"), 1234.5);
    assert_eq!(num("VALUE(\"50%\")"), 0.5);
    assert_eq!(err("VALUE(\"abc\")"), CellError::Value);
    assert_eq!(text("1/3&\"\""), "0.333333333333333");
    assert_eq!(text("CHAR(65)"), "A");
    assert_eq!(num("CODE(\"a\")"), 97.0);
}

#[test]
fn dates_and_times() {
    assert_eq!(num("DATE(1900,3,1)"), 61.0);
    assert_eq!(num("DATE(1900,1,1)"), 1.0);
    assert_eq!(num("DATE(2024,1,31)"), 45322.0);
    assert_eq!(num("DATE(2024,14,1)"), num("DATE(2025,2,1)"));
    assert_eq!(num("DATE(2024,3,0)"), num("DATE(2024,2,29)"));
    assert_eq!(num("DATE(24,1,1)"), num("DATE(1924,1,1)"));
    assert_eq!(num("EOMONTH(DATE(2024,1,31),1)"), num("DATE(2024,2,29)"));
    assert_eq!(num("EOMONTH(DATE(2024,1,15),-1)"), num("DATE(2023,12,31)"));
    assert_eq!(num("EDATE(DATE(2024,1,31),1)"), num("DATE(2024,2,29)"));
    assert_eq!(num("WEEKDAY(1)"), 1.0);
    assert_eq!(num("WEEKDAY(DATE(2024,3,5))"), 3.0);
    assert_eq!(num("WEEKDAY(DATE(2024,3,5),2)"), 2.0);
    assert_eq!(num("WEEKDAY(DATE(2024,3,5),3)"), 1.0);
    assert_eq!(num("YEAR(45356)"), 2024.0);
    assert_eq!(num("MONTH(45356)"), 3.0);
    assert_eq!(num("DAY(45356)"), 5.0);
    assert_eq!(num("DAY(60)"), 29.0);
    assert!(close(num("TIME(12,30,0)"), 0.520833333333333, 1e-14));
    assert_eq!(num("TIME(25,0,0)"), num("TIME(1,0,0)"));
    assert_eq!(num("HOUR(0.75)"), 18.0);
    assert_eq!(num("MINUTE(TIME(1,59,30))"), 59.0);
    assert_eq!(num("SECOND(TIME(1,59,30))"), 30.0);
    assert_eq!(num("DAYS(DATE(2024,3,1),DATE(2024,2,1))"), 29.0);
    assert_eq!(num("NETWORKDAYS(DATE(2024,3,1),DATE(2024,3,31))"), 21.0);
    assert_eq!(num("NETWORKDAYS(DATE(2024,3,1),DATE(2024,3,31),DATE(2024,3,29))"), 20.0);
    assert_eq!(num("WORKDAY(DATE(2024,3,1),5)"), num("DATE(2024,3,8)"));
    assert_eq!(num("WORKDAY(DATE(2024,3,8),-5)"), num("DATE(2024,3,1)"));
    let today = num("TODAY()");
    assert!(today > 45000.0 && today.fract() == 0.0);
    let now = num("NOW()");
    assert!(now >= today && now < today + 1.0);
}

#[test]
fn finance() {
    assert!(close(num("PMT(0.05/12,360,200000)"), -1073.643246, 1e-6));
    assert!(close(num("PMT(0,10,1000)"), -100.0, 1e-12));
    assert!(close(num("FV(0.06/12,10,-200,-500,1)"), 2581.40337406012, 1e-8));
    assert!(close(num("PV(0.08/12,240,500)"), -59777.1458511878, 1e-7));
    assert!(close(num("NPV(0.1,-10000,3000,4200,6800)"), 1188.44341233522, 1e-8));
    assert!(close(num("NPER(0.01,-100,1000)"), 10.5886444594956, 1e-9));
    assert!(close(num("RATE(48,-200,8000)"), 0.00770147248820165, 1e-10));
    let mut b = Book::new();
    let flows: Vec<Vec<String>> = ["-100", "30", "40", "50"].iter().map(|s| vec![s.to_string()]).collect();
    b.set_inputs(0, at("A1"), &flows).unwrap();
    let irr = match ev_in(&mut b, "IRR(A1:A4)") {
        Value::Number(n) => n,
        v => panic!("{v:?}"),
    };
    assert!(close(irr, 0.0889633947, 1e-8), "{irr}");
    let irr2 = match ev_in(&mut b, "IRR(A1:A4,0.5)") {
        Value::Number(n) => n,
        v => panic!("{v:?}"),
    };
    assert!(close(irr2, irr, 1e-9));
}

#[test]
fn function_list_is_sorted_and_complete() {
    let f = aos_core::formula::FUNCTIONS;
    assert!(f.windows(2).all(|w| w[0] < w[1]));
    for name in [
        "SUM", "AVERAGE", "XLOOKUP", "TEXTJOIN", "NETWORKDAYS", "IRR", "RANDBETWEEN", "STDEV", "VAR", "SUMIFS", "AVERAGEIFS", "XMATCH",
    ] {
        assert!(f.contains(&name), "{name} missing");
    }
    assert!(f.len() >= 120);
}

#[test]
fn display_of_results() {
    let mut b = Book::new();
    for (i, (src, shown)) in [
        ("=0.1+0.2", "0.3"),
        ("=1/3", "0.333333333"),
        ("=123456789012", "1.23457E+11"),
        ("=2/3*100000", "66666.66667"),
        ("=-1/3", "-0.33333333"),
        ("=TRUE", "TRUE"),
        ("=1/0", "#DIV/0!"),
        ("=DATE(2024,3,5)", "3/5/2024"),
        ("=0.000001234", "1.234E-06"),
    ]
    .iter()
    .enumerate()
    {
        let c = CellRef::new(i as u32, 0);
        b.set_input(0, c, src).unwrap();
        assert_eq!(b.view(0, c).text, *shown, "{src}");
    }
    // A cell keeps the date format a date formula gave it, as in Excel.
    b.set_input(0, at("A8"), "=45356").unwrap();
    assert_eq!(b.view(0, at("A8")).text, "3/5/2024");
}

#[test]
fn defined_names() {
    let mut b = data();
    b.define_name("Fruit", "Sheet1!$B$1:$B$5").unwrap();
    b.define_name("Rate", "0.1").unwrap();
    assert_eq!(ev_in(&mut b, "COUNTIF(Fruit,\"apple\")"), Value::Number(2.0));
    assert_eq!(ev_in(&mut b, "100*Rate"), Value::Number(10.0));
    assert!(b.define_name("A1", "1").is_err());
    assert!(b.define_name("bad name", "1").is_err());
    // Redefining a name recalculates what uses it.
    b.set_input(0, at("Y1"), "=Rate*2").unwrap();
    b.define_name("Rate", "0.5").unwrap();
    assert_eq!(b.value(0, at("Y1")), &Value::Number(1.0));
}

#[test]
fn sheet_references() {
    let mut b = Book::new();
    let s2 = b.add_sheet(1);
    b.rename_sheet(s2, "My Data").unwrap();
    b.set_input(s2, at("B2"), "21").unwrap();
    b.set_input(0, at("A1"), "='My Data'!B2*2").unwrap();
    assert_eq!(b.value(0, at("A1")), &Value::Number(42.0));
    b.set_input(0, at("A2"), "=SUM('my data'!A1:C3)").unwrap();
    assert_eq!(b.value(0, at("A2")), &Value::Number(21.0));
    b.set_input(0, at("A3"), "=Nope!A1").unwrap();
    assert_eq!(b.value(0, at("A3")), &Value::Error(CellError::Ref));
    b.set_input(s2, at("B2"), "1").unwrap();
    assert_eq!(b.value(0, at("A1")), &Value::Number(2.0));
}
