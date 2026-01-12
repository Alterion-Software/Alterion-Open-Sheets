//! Excel's automatic value axis: where it starts and ends and how far apart
//! its labelled ticks are.
//!
//! The rules, as Excel applies them: zero is included when every value is on
//! one side of it and the values are not bunched far from it (the smallest
//! is less than five sixths of the largest); the top gets a little room (5%
//! of the spread) before it is rounded up to a whole major unit; and the
//! major unit is the smallest 1, 2 or 5 times a power of ten that needs no
//! more than ten intervals.

/// A value axis: its bounds and the distance between labelled ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub min: f64,
    pub max: f64,
    pub major: f64,
}

impl Scale {
    /// The labelled values from `min` to `max`.
    pub fn ticks(&self) -> Vec<f64> {
        let n = ((self.max - self.min) / self.major).round().max(0.0) as usize;
        (0..=n.min(100)).map(|i| clean(self.min + i as f64 * self.major)).collect()
    }

    /// Where `v` falls between `min` (0) and `max` (1).
    pub fn frac(&self, v: f64) -> f64 {
        if self.max > self.min { (v - self.min) / (self.max - self.min) } else { 0.0 }
    }
}

/// Round away the float noise of adding steps, so 0.1 * 3 labels as 0.3.
fn clean(v: f64) -> f64 {
    let r = (v * 1e9).round() / 1e9;
    if r == 0.0 { 0.0 } else { r }
}

/// The smallest 1, 2 or 5 times a power of ten that covers `span` in no more
/// than ten steps.
pub fn major_unit(span: f64) -> f64 {
    if span <= 0.0 || !span.is_finite() {
        return 1.0;
    }
    let raw = span / 10.0;
    let pow = 10f64.powf(raw.log10().floor());
    for m in [1.0, 2.0, 5.0, 10.0] {
        if m * pow >= raw * (1.0 - 1e-9) {
            return m * pow;
        }
    }
    10.0 * pow
}

/// The automatic axis for data from `lo` to `hi`, with `fixed_min` and
/// `fixed_max` (the Format Axis bounds) kept where given.
pub fn nice(lo: f64, hi: f64, fixed_min: Option<f64>, fixed_max: Option<f64>) -> Scale {
    let (mut lo, mut hi) = if lo.is_finite() && hi.is_finite() && lo <= hi { (lo, hi) } else { (0.0, 1.0) };
    if lo >= 0.0 && lo < hi * 5.0 / 6.0 {
        lo = 0.0;
    } else if hi <= 0.0 && hi > lo * 5.0 / 6.0 {
        hi = 0.0;
    }
    if lo == hi {
        if lo == 0.0 {
            hi = 1.0;
        } else if lo > 0.0 {
            lo = 0.0;
        } else {
            hi = 0.0;
        }
    }
    let lo = fixed_min.unwrap_or(lo);
    let hi = fixed_max.unwrap_or(hi);
    let room = (hi - lo) * 0.05;
    let top = if fixed_max.is_some() || hi == 0.0 { hi } else { hi + room };
    let bottom = if fixed_min.is_some() || lo == 0.0 { lo } else { lo - room };
    let major = major_unit(top - bottom);
    let min = fixed_min.unwrap_or_else(|| clean((bottom / major).floor() * major));
    let max = fixed_max.unwrap_or_else(|| clean((top / major).ceil() * major));
    let max = if max <= min { min + major } else { max };
    Scale { min, max, major }
}
