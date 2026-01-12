//! Starting points offered on the welcome screen. Each is built through the
//! same editing calls the application uses, so a template is exactly what a
//! person could have typed, and its formulas are live.

use crate::addr::{CellRef, Range};
use crate::book::Book;
use crate::style::{Border, BorderStyle, HAlign, Rgb, Style};

pub const ALL: &[(&str, &str, &str)] = &[
    ("blank", "Blank workbook", "An empty sheet."),
    ("budget", "Monthly budget", "Income and expenses by category, with planned against actual and the difference."),
    ("invoice", "Invoice", "A one-page invoice with line items, subtotal, tax and total."),
    ("todo", "To-do list", "Tasks with due dates, priority and a done column, ready to sort and filter."),
    ("loan", "Loan amortization", "Monthly payment from PMT and a payment-by-payment schedule of interest and principal."),
];

const ACCENT: Rgb = 0x2F5F5F;
const BAND: Rgb = 0xE8F0F0;

/// A small builder over a book's first sheet that panics on nothing: inputs
/// here are fixed text known to parse, so errors are ignored by design.
struct T {
    book: Book,
}

impl T {
    fn new(name: &str) -> T {
        let mut book = Book::new();
        let _ = book.rename_sheet(0, name);
        T { book }
    }

    fn put(&mut self, a1: &str, text: &str) {
        if let Some(c) = CellRef::parse(a1) {
            let _ = self.book.set_input(0, c, text);
        }
    }

    fn row(&mut self, a1: &str, items: &[&str]) {
        if let Some(c) = CellRef::parse(a1) {
            let _ = self.book.set_inputs(0, c, &[items.iter().map(|s| s.to_string()).collect()]);
        }
    }

    fn style(&mut self, a1: &str, f: &dyn Fn(&mut Style)) {
        if let Some(r) = Range::parse(a1) {
            self.book.apply_style(0, &[r], f);
        }
    }

    fn width(&mut self, first: u32, last: u32, px: f32) {
        self.book.set_col_width(0, first, last, px);
    }

    fn title(&mut self, a1: &str, text: &str) {
        self.put(a1, text);
        self.style(a1, &|s| {
            s.bold = true;
            s.size = Some(18.0);
            s.color = Some(ACCENT);
        });
    }

    fn header(&mut self, range: &str) {
        self.style(range, &|s| {
            s.bold = true;
            s.color = Some(0xFFFFFF);
            s.fill = Some(ACCENT);
        });
    }

    fn total_line(&mut self, range: &str) {
        self.style(range, &|s| {
            s.bold = true;
            s.borders.top = Border { style: BorderStyle::Thin, color: Some(ACCENT) };
            s.borders.bottom = Border { style: BorderStyle::Double, color: Some(ACCENT) };
        });
    }

    fn money(&mut self, range: &str) {
        self.style(range, &|s| s.num_fmt = "$#,##0.00".into());
    }

    fn done(mut self) -> Book {
        self.book.clear_history();
        self.book
    }
}

fn budget() -> Book {
    let mut t = T::new("Budget");
    t.title("A1", "Monthly Budget");
    t.width(0, 0, 180.0);
    t.width(1, 3, 100.0);
    t.row("A3", &["Income", "Planned", "Actual", "Difference"]);
    t.header("A3:D3");
    let income = [("Salary", 4200), ("Side work", 600), ("Other", 0)];
    for (i, (name, amount)) in income.iter().enumerate() {
        let r = 4 + i;
        t.row(&format!("A{r}"), &[name, &amount.to_string(), &amount.to_string(), &format!("=C{r}-B{r}")]);
    }
    t.row("A7", &["Total income", "=SUM(B4:B6)", "=SUM(C4:C6)", "=C7-B7"]);
    t.total_line("A7:D7");
    t.row("A9", &["Expenses", "Planned", "Actual", "Difference"]);
    t.header("A9:D9");
    let expenses = [
        ("Housing", 1500, 1500),
        ("Utilities", 220, 205),
        ("Groceries", 600, 642),
        ("Transport", 300, 276),
        ("Insurance", 180, 180),
        ("Health", 100, 45),
        ("Entertainment", 200, 238),
        ("Savings", 800, 800),
        ("Other", 150, 90),
    ];
    for (i, (name, plan, actual)) in expenses.iter().enumerate() {
        let r = 10 + i;
        t.row(&format!("A{r}"), &[name, &plan.to_string(), &actual.to_string(), &format!("=B{r}-C{r}")]);
        if i % 2 == 1 {
            t.style(&format!("A{r}:D{r}"), &|s| s.fill = Some(BAND));
        }
    }
    t.row("A19", &["Total expenses", "=SUM(B10:B18)", "=SUM(C10:C18)", "=B19-C19"]);
    t.total_line("A19:D19");
    t.row("A21", &["Left over", "=B7-B19", "=C7-C19", "=C21-B21"]);
    t.style("A21:D21", &|s| {
        s.bold = true;
        s.size = Some(13.0);
    });
    t.money("B4:D21");
    t.style("D4:D21", &|s| s.num_fmt = "$#,##0.00;[Red]-$#,##0.00".into());
    t.book.set_freeze(0, CellRef::parse("A4"));
    t.done()
}

fn invoice() -> Book {
    let mut t = T::new("Invoice");
    t.title("A1", "INVOICE");
    t.width(0, 0, 260.0);
    t.width(1, 3, 100.0);
    t.row("A3", &["Your Company Name", "", "Invoice #", "1001"]);
    t.row("A4", &["123 Street Address", "", "Date", "=TODAY()"]);
    t.row("A5", &["City, State ZIP", "", "Due", "=D4+30"]);
    t.style("C3:C5", &|s| {
        s.bold = true;
        s.h_align = HAlign::Right;
    });
    t.put("A7", "Bill to:");
    t.style("A7", &|s| s.bold = true);
    t.put("A8", "Customer Name");
    t.put("A9", "Customer Address");
    t.row("A11", &["Description", "Quantity", "Unit price", "Amount"]);
    t.header("A11:D11");
    let items = [("Consulting (hours)", "12", "95"), ("Design work", "1", "450"), ("Hosting, 12 months", "1", "120")];
    for r in 12..=21 {
        let i = r - 12;
        if let Some((d, q, p)) = items.get(i) {
            t.row(&format!("A{r}"), &[d, q, p]);
        }
        t.put(&format!("D{r}"), &format!("=IF(B{r}=\"\",\"\",B{r}*C{r})"));
        if i % 2 == 1 {
            t.style(&format!("A{r}:D{r}"), &|s| s.fill = Some(BAND));
        }
    }
    t.row("C23", &["Subtotal", "=SUM(D12:D21)"]);
    t.row("C24", &["Tax rate", "8%"]);
    t.row("C25", &["Tax", "=ROUND(D23*D24,2)"]);
    t.row("C26", &["Total", "=D23+D25"]);
    t.style("C23:C26", &|s| {
        s.bold = true;
        s.h_align = HAlign::Right;
    });
    t.money("C12:C21");
    t.money("D12:D23");
    t.money("D25:D26");
    t.total_line("C26:D26");
    t.put("A28", "Thank you for your business.");
    t.style("A28", &|s| s.italic = true);
    t.done()
}

fn todo() -> Book {
    let mut t = T::new("To-do");
    t.title("A1", "To-do List");
    t.width(0, 0, 40.0);
    t.width(1, 1, 300.0);
    t.width(2, 3, 90.0);
    t.width(4, 4, 70.0);
    t.row("A3", &["#", "Task", "Due", "Priority", "Done"]);
    t.header("A3:E3");
    let tasks = [
        ("Plan the week", "High", "Yes"),
        ("Reply to emails", "Medium", "No"),
        ("Book dentist appointment", "Low", "No"),
        ("Prepare report draft", "High", "No"),
        ("Water the plants", "Low", "Yes"),
    ];
    for (i, (task, prio, done)) in tasks.iter().enumerate() {
        let r = 4 + i;
        t.row(&format!("A{r}"), &[&format!("{}", i + 1), task, &format!("=TODAY()+{}", i * 2), prio, done]);
    }
    t.style("C4:C40", &|s| s.num_fmt = "ddd m/d".into());
    t.style("A4:A40", &|s| s.h_align = HAlign::Center);
    t.style("D4:E40", &|s| s.h_align = HAlign::Center);
    t.row("G3", &["Open tasks", "=COUNTIF(E4:E40,\"No\")"]);
    t.row("G4", &["Done", "=COUNTIF(E4:E40,\"Yes\")"]);
    t.row("G5", &["Progress", "=IFERROR(H4/(H3+H4),0)"]);
    t.style("H5", &|s| s.num_fmt = "0%".into());
    t.style("G3:G5", &|s| s.bold = true);
    t.width(6, 6, 100.0);
    if let Some(r) = Range::parse("A3:E40") {
        t.book.set_filter(0, Some(r));
    }
    t.book.set_freeze(0, CellRef::parse("A4"));
    t.done()
}

fn loan() -> Book {
    let mut t = T::new("Loan");
    t.title("A1", "Loan Amortization");
    t.width(0, 0, 150.0);
    t.width(1, 4, 110.0);
    t.row("A3", &["Loan amount", "200000"]);
    t.row("A4", &["Annual interest rate", "6.5%"]);
    t.row("A5", &["Term (years)", "30"]);
    t.row("A6", &["Payments per year", "12"]);
    t.row("A7", &["Start date", "1/1/2026"]);
    t.row("A9", &["Monthly payment", "=-PMT(B4/B6,B5*B6,B3)"]);
    t.row("A10", &["Total interest", "=B9*B5*B6-B3"]);
    t.money("B3");
    t.money("B9:B10");
    t.style("A3:A10", &|s| s.bold = true);
    t.style("B3:B7", &|s| s.fill = Some(0xFFF8DC));
    t.style("A9:B9", &|s| s.size = Some(13.0));
    t.row("A12", &["Payment", "Date", "Interest", "Principal", "Balance"]);
    t.header("A12:E12");
    // A full 30-year monthly schedule; rows after the last payment show blanks.
    for n in 1..=360u32 {
        let r = 12 + n;
        let prev = if n == 1 { "$B$3".to_string() } else { format!("E{}", r - 1) };
        t.row(
            &format!("A{r}"),
            &[
                &format!("=IF({n}>$B$5*$B$6,\"\",{n})"),
                &format!("=IF(A{r}=\"\",\"\",EDATE($B$7,{}))", n - 1),
                &format!("=IF(A{r}=\"\",\"\",ROUND({prev}*$B$4/$B$6,2))"),
                &format!("=IF(A{r}=\"\",\"\",MIN({prev},$B$9-C{r}))"),
                &format!("=IF(A{r}=\"\",\"\",MAX(0,{prev}-D{r}))"),
            ],
        );
    }
    t.style("B13:B372", &|s| s.num_fmt = "mmm yyyy".into());
    t.money("C13:E372");
    t.book.set_freeze(0, CellRef::parse("A13"));
    t.done()
}

/// Build a template by id; None for an unknown id.
pub fn build(id: &str) -> Option<Book> {
    Some(match id {
        "blank" => Book::new(),
        "budget" => budget(),
        "invoice" => invoice(),
        "todo" => todo(),
        "loan" => loan(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Value;

    #[test]
    fn every_template_builds_without_errors() {
        for (id, _, _) in ALL {
            let b = build(id).unwrap_or_else(|| panic!("{id} did not build"));
            assert!(!b.can_undo(), "{id} left undo history");
            for s in 0..b.sheets().len() {
                let sheet = b.sheet(s);
                if let Some(u) = sheet.used_range() {
                    for (c, cell) in sheet.cells_in(u) {
                        assert!(!matches!(cell.value, Value::Error(_)), "{id} {} is {:?}", c.a1(), cell.value);
                    }
                }
            }
        }
        assert!(build("nope").is_none());
    }

    #[test]
    fn loan_payment_matches_excel() {
        let b = build("loan").unwrap();
        let pay = b.value(0, CellRef::parse("B9").unwrap()).as_number().unwrap();
        assert!((pay - 1264.136046).abs() < 1e-5, "{pay}");
        // The balance is paid off at the last payment.
        let last = b.value(0, CellRef::parse("E372").unwrap()).as_number().unwrap();
        assert!(last.abs() < 1.0, "{last}");
        let budget = build("budget").unwrap();
        assert_eq!(budget.value(0, CellRef::parse("B7").unwrap()), &Value::Number(4800.0));
    }
}
