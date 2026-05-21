//! What a cell holds once it has been typed or calculated.

/// A cell's value. Formulas evaluate to one of these too.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Value {
    #[default]
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    Error(CellError),
}

/// Excel's error values, plus the one Excel shows as a warning dialog
/// instead: a cell caught in a circular reference.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CellError {
    Null,
    Div0,
    Value,
    Ref,
    Name,
    Num,
    NA,
    Circular,
    /// An array result with no room to spill into.
    Spill,
}

impl CellError {
    pub fn as_str(self) -> &'static str {
        match self {
            CellError::Null => "#NULL!",
            CellError::Div0 => "#DIV/0!",
            CellError::Value => "#VALUE!",
            CellError::Ref => "#REF!",
            CellError::Name => "#NAME?",
            CellError::Num => "#NUM!",
            CellError::NA => "#N/A",
            CellError::Circular => "#CIRC!",
            CellError::Spill => "#SPILL!",
        }
    }

    /// The error a piece of text names, case-insensitive, as typed into a
    /// cell or found in a file.
    pub fn parse(s: &str) -> Option<Self> {
        let up = s.trim().to_ascii_uppercase();
        [
            CellError::Null,
            CellError::Div0,
            CellError::Value,
            CellError::Ref,
            CellError::Name,
            CellError::Num,
            CellError::NA,
            CellError::Spill,
        ]
        .into_iter()
        .find(|e| e.as_str() == up)
    }

    /// ERROR.TYPE numbering, which is also how errors sort among themselves.
    pub fn code(self) -> u8 {
        match self {
            CellError::Null => 1,
            CellError::Div0 => 2,
            CellError::Value => 3,
            CellError::Ref => 4,
            CellError::Name => 5,
            CellError::Num => 6,
            CellError::NA => 7,
            CellError::Circular => 8,
            CellError::Spill => 9,
        }
    }
}

impl Value {
    pub fn is_empty(&self) -> bool {
        matches!(self, Value::Empty)
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }

    /// A number value, with the result cleaned the way Excel stores results:
    /// infinities and NaN are not numbers a cell can hold.
    pub fn num(n: f64) -> Value {
        if n.is_finite() { Value::Number(if n == 0.0 { 0.0 } else { n }) } else { Value::Error(CellError::Num) }
    }
}

/// Round to 15 significant digits, the precision Excel keeps and compares at.
///
/// Excel stores doubles but never shows or compares beyond 15 digits, which is
/// why `=0.1+0.2=0.3` is TRUE there. Rounding through the decimal text is
/// exact where arithmetic on the double would not be.
pub fn round15(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    format!("{x:.14e}").parse().unwrap_or(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifteen_digit_rounding() {
        assert_eq!(round15(0.1 + 0.2), 0.3);
        assert_eq!(round15(1.0 / 3.0), 0.333333333333333);
        assert_eq!(round15(-123_456_789.123_456_7), -123456789.123457);
        assert_eq!(CellError::parse("#n/a"), Some(CellError::NA));
        assert_eq!(CellError::parse("#CIRC!"), None);
        assert_eq!(Value::num(f64::INFINITY), Value::Error(CellError::Num));
    }
}
