//! What the formula aids say about each function: its category, its
//! arguments and one line on what it does. Autocomplete, the argument tip,
//! Insert Function and Function Arguments all read it.
//!
//! One line per function: `NAME|category|arguments|description`. An argument
//! in brackets is optional, and a list ending in `...` repeats its last
//! numbered group (the arguments whose names end in 2). The test below holds
//! the list to the engine's: the same names, and argument counts the parser
//! accepts.

use std::sync::OnceLock;

/// Excel's function categories, in the order Insert Function lists them.
pub const CATEGORIES: [&str; 10] = [
    "Financial",
    "Date & Time",
    "Math & Trig",
    "Statistical",
    "Lookup & Reference",
    "Text",
    "Logical",
    "Information",
    "Engineering",
    "Compatibility",
];

/// One function, as the aids describe it.
#[derive(Debug)]
pub struct Function {
    pub name: &'static str,
    pub category: &'static str,
    /// The argument names, optional ones in brackets.
    pub params: Vec<&'static str>,
    /// Whether the last numbered group repeats.
    pub variadic: bool,
    pub description: &'static str,
}

impl Function {
    /// How many arguments must be given.
    pub fn required(&self) -> usize {
        self.params.iter().filter(|p| !p.starts_with('[')).count()
    }

    /// How many arguments repeat at the end of a variadic list.
    fn group(&self) -> usize {
        let n = self.params.iter().filter(|p| p.trim_end_matches(']').ends_with('2')).count();
        n.max(1).min(self.params.len().max(1))
    }

    /// Which listed argument the `index`th one given is: past the end of a
    /// variadic list the repeating group comes round again.
    pub fn param_for(&self, index: usize) -> Option<usize> {
        let listed = self.params.len();
        if index < listed {
            return Some(index);
        }
        if !self.variadic || listed == 0 {
            return None;
        }
        let group = self.group();
        Some(listed - group + (index - listed) % group)
    }

    /// The signature as the tip writes it: `SUM(number1, [number2], ...)`.
    pub fn signature(&self) -> String {
        let mut parts: Vec<&str> = self.params.clone();
        if self.variadic {
            parts.push("...");
        }
        format!("{}({})", self.name, parts.join(", "))
    }
}

/// Every function, sorted by name.
pub fn all() -> &'static [Function] {
    static ALL: OnceLock<Vec<Function>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut out: Vec<Function> = DATA
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .filter_map(|line| {
                let mut parts = line.splitn(4, '|');
                let name = parts.next()?;
                let category = category(parts.next()?);
                let args = parts.next()?;
                let description = parts.next()?;
                let mut params: Vec<&'static str> =
                    args.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
                let variadic = params.last() == Some(&"...");
                if variadic {
                    params.pop();
                }
                Some(Function { name, category, params, variadic, description })
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(b.name));
        out
    })
}

/// The function of that name, any case.
pub fn get(name: &str) -> Option<&'static Function> {
    let upper = name.to_ascii_uppercase();
    let upper = upper.strip_prefix("_XLFN.").unwrap_or(&upper);
    all().binary_search_by(|f| f.name.cmp(upper)).ok().map(|i| &all()[i])
}

fn category(code: &str) -> &'static str {
    match code {
        "F" => CATEGORIES[0],
        "D" => CATEGORIES[1],
        "M" => CATEGORIES[2],
        "S" => CATEGORIES[3],
        "L" => CATEGORIES[4],
        "T" => CATEGORIES[5],
        "B" => CATEGORIES[6],
        "I" => CATEGORIES[7],
        "E" => CATEGORIES[8],
        _ => CATEGORIES[9],
    }
}

const DATA: &str = "
ABS|M|number|Returns the absolute value of a number.
ACOS|M|number|Returns the arccosine of a number, in radians.
ACOSH|M|number|Returns the inverse hyperbolic cosine of a number.
ACOT|M|number|Returns the arccotangent of a number, in radians.
ACOTH|M|number|Returns the inverse hyperbolic cotangent of a number.
AGGREGATE|M|function_num, options, ref1, [ref2], ...|Returns an aggregate of a list, optionally ignoring hidden rows and errors.
AND|B|logical1, [logical2], ...|Returns TRUE when every argument is TRUE.
ARABIC|M|text|Converts a Roman numeral to an Arabic number.
ARRAYTOTEXT|T|array, [format]|Returns the values of an array as text.
ASIN|M|number|Returns the arcsine of a number, in radians.
ASINH|M|number|Returns the inverse hyperbolic sine of a number.
ATAN|M|number|Returns the arctangent of a number, in radians.
ATAN2|M|x_num, y_num|Returns the arctangent of x and y coordinates, in radians.
ATANH|M|number|Returns the inverse hyperbolic tangent of a number.
AVEDEV|S|number1, [number2], ...|Returns the average absolute deviation of values from their mean.
AVERAGE|S|number1, [number2], ...|Returns the average (arithmetic mean) of its arguments.
AVERAGEA|S|value1, [value2], ...|Returns the average of its arguments, counting text as 0 and logical values.
AVERAGEIF|S|range, criteria, [average_range]|Returns the average of the cells that meet one condition.
AVERAGEIFS|S|average_range, criteria_range1, criteria1, [criteria_range2], [criteria2], ...|Returns the average of the cells that meet several conditions.
BASE|M|number, radix, [min_length]|Converts a number to text in the given base.
BETA.DIST|S|x, alpha, beta, cumulative, [A], [B]|Returns the beta distribution.
BETA.INV|S|probability, alpha, beta, [A], [B]|Returns the inverse of the cumulative beta distribution.
BETADIST|C|x, alpha, beta, [A], [B]|Returns the cumulative beta distribution.
BETAINV|C|probability, alpha, beta, [A], [B]|Returns the inverse of the cumulative beta distribution.
BIN2DEC|E|number|Converts a binary number to decimal.
BIN2HEX|E|number, [places]|Converts a binary number to hexadecimal.
BIN2OCT|E|number, [places]|Converts a binary number to octal.
BINOM.DIST|S|number_s, trials, probability_s, cumulative|Returns the binomial distribution probability.
BINOM.DIST.RANGE|S|trials, probability_s, number_s, [number_s2]|Returns the probability of a trial result falling in a range.
BINOM.INV|S|trials, probability_s, alpha|Returns the smallest value whose cumulative binomial distribution reaches alpha.
BINOMDIST|C|number_s, trials, probability_s, cumulative|Returns the binomial distribution probability.
BITAND|E|number1, number2|Returns the bitwise AND of two numbers.
BITLSHIFT|E|number, shift_amount|Returns a number shifted left by some bits.
BITOR|E|number1, number2|Returns the bitwise OR of two numbers.
BITRSHIFT|E|number, shift_amount|Returns a number shifted right by some bits.
BITXOR|E|number1, number2|Returns the bitwise exclusive OR of two numbers.
CEILING|C|number, significance|Rounds a number up to the nearest multiple of significance.
CEILING.MATH|M|number, [significance], [mode]|Rounds a number up to the nearest integer or multiple of significance.
CEILING.PRECISE|M|number, [significance]|Rounds a number up to the nearest multiple, whatever its sign.
CHAR|T|number|Returns the character with the given code.
CHIDIST|C|x, deg_freedom|Returns the right-tailed probability of the chi-squared distribution.
CHIINV|C|probability, deg_freedom|Returns the inverse of the right-tailed chi-squared distribution.
CHISQ.DIST|S|x, deg_freedom, cumulative|Returns the left-tailed chi-squared distribution.
CHISQ.DIST.RT|S|x, deg_freedom|Returns the right-tailed chi-squared distribution.
CHISQ.INV|S|probability, deg_freedom|Returns the inverse of the left-tailed chi-squared distribution.
CHISQ.INV.RT|S|probability, deg_freedom|Returns the inverse of the right-tailed chi-squared distribution.
CHISQ.TEST|S|actual_range, expected_range|Returns the chi-squared test for independence.
CHITEST|C|actual_range, expected_range|Returns the chi-squared test for independence.
CHOOSE|L|index_num, value1, [value2], ...|Chooses a value from a list by its position.
CHOOSECOLS|L|array, col_num1, [col_num2], ...|Returns the given columns of an array.
CHOOSEROWS|L|array, row_num1, [row_num2], ...|Returns the given rows of an array.
CLEAN|T|text|Removes all nonprinting characters from text.
CODE|T|text|Returns the code of the first character in text.
COLUMN|L|[reference]|Returns the column number of a reference.
COLUMNS|L|array|Returns the number of columns in a reference or array.
COMBIN|M|number, number_chosen|Returns the number of combinations of a set size.
COMBINA|M|number, number_chosen|Returns the number of combinations with repetitions.
COMPLEX|E|real_num, i_num, [suffix]|Builds a complex number from real and imaginary parts.
CONCAT|T|text1, [text2], ...|Joins several text items, ranges included, into one.
CONCATENATE|T|text1, [text2], ...|Joins several text items into one.
CONFIDENCE|C|alpha, standard_dev, size|Returns the confidence interval for a population mean, normal distribution.
CONFIDENCE.NORM|S|alpha, standard_dev, size|Returns the confidence interval for a population mean, normal distribution.
CONFIDENCE.T|S|alpha, standard_dev, size|Returns the confidence interval for a population mean, Student's t.
CONVERT|E|number, from_unit, to_unit|Converts a number from one unit of measure to another.
CORREL|S|array1, array2|Returns the correlation coefficient of two data sets.
COS|M|number|Returns the cosine of an angle.
COSH|M|number|Returns the hyperbolic cosine of a number.
COT|M|number|Returns the cotangent of an angle.
COTH|M|number|Returns the hyperbolic cotangent of a number.
COUNT|S|value1, [value2], ...|Counts the cells that contain numbers.
COUNTA|S|value1, [value2], ...|Counts the cells that are not empty.
COUNTBLANK|S|range|Counts the empty cells in a range.
COUNTIF|S|range, criteria|Counts the cells that meet one condition.
COUNTIFS|S|criteria_range1, criteria1, [criteria_range2], [criteria2], ...|Counts the cells that meet several conditions.
COVAR|C|array1, array2|Returns the population covariance of two data sets.
COVARIANCE.P|S|array1, array2|Returns the population covariance of two data sets.
COVARIANCE.S|S|array1, array2|Returns the sample covariance of two data sets.
CRITBINOM|C|trials, probability_s, alpha|Returns the smallest value whose cumulative binomial distribution reaches alpha.
CSC|M|number|Returns the cosecant of an angle.
CSCH|M|number|Returns the hyperbolic cosecant of a number.
CUMIPMT|F|rate, nper, pv, start_period, end_period, type|Returns the interest paid on a loan between two periods.
CUMPRINC|F|rate, nper, pv, start_period, end_period, type|Returns the principal paid on a loan between two periods.
DATE|D|year, month, day|Returns the serial number of a date.
DATEVALUE|D|date_text|Converts a date written as text to a serial number.
DAY|D|serial_number|Returns the day of the month, 1 to 31.
DAYS|D|end_date, start_date|Returns the number of days between two dates.
DB|F|cost, salvage, life, period, [month]|Returns depreciation by the fixed declining balance method.
DDB|F|cost, salvage, life, period, [factor]|Returns depreciation by the double declining balance method.
DEC2BIN|E|number, [places]|Converts a decimal number to binary.
DEC2HEX|E|number, [places]|Converts a decimal number to hexadecimal.
DEC2OCT|E|number, [places]|Converts a decimal number to octal.
DECIMAL|M|text, radix|Converts text in a given base to a decimal number.
DEGREES|M|angle|Converts radians to degrees.
DELTA|E|number1, [number2]|Tests whether two numbers are equal.
DEVSQ|S|number1, [number2], ...|Returns the sum of squares of deviations from the mean.
DOLLAR|T|number, [decimals]|Converts a number to text in currency format.
DROP|L|array, rows, [columns]|Drops rows or columns from the start or end of an array.
EDATE|D|start_date, months|Returns the date some months before or after a date.
EFFECT|F|nominal_rate, npery|Returns the effective annual interest rate.
EOMONTH|D|start_date, months|Returns the last day of the month some months away.
ERF|E|lower_limit, [upper_limit]|Returns the error function.
ERF.PRECISE|E|x|Returns the error function from 0 to x.
ERFC|E|x|Returns the complementary error function.
ERFC.PRECISE|E|x|Returns the complementary error function from x to infinity.
EVEN|M|number|Rounds a number up to the nearest even integer.
EXACT|T|text1, text2|Tests whether two texts are exactly the same, case included.
EXP|M|number|Returns e raised to a power.
EXPAND|L|array, rows, [columns], [pad_with]|Expands an array to the given size.
EXPON.DIST|S|x, lambda, cumulative|Returns the exponential distribution.
EXPONDIST|C|x, lambda, cumulative|Returns the exponential distribution.
F.DIST|S|x, deg_freedom1, deg_freedom2, cumulative|Returns the left-tailed F probability distribution.
F.DIST.RT|S|x, deg_freedom1, deg_freedom2|Returns the right-tailed F probability distribution.
F.INV|S|probability, deg_freedom1, deg_freedom2|Returns the inverse of the left-tailed F distribution.
F.INV.RT|S|probability, deg_freedom1, deg_freedom2|Returns the inverse of the right-tailed F distribution.
F.TEST|S|array1, array2|Returns the result of an F-test.
FACT|M|number|Returns the factorial of a number.
FACTDOUBLE|M|number|Returns the double factorial of a number.
FALSE|B||Returns the logical value FALSE.
FDIST|C|x, deg_freedom1, deg_freedom2|Returns the right-tailed F probability distribution.
FILTER|L|array, include, [if_empty]|Filters an array by a condition.
FIND|T|find_text, within_text, [start_num]|Finds text within text, case sensitive.
FINV|C|probability, deg_freedom1, deg_freedom2|Returns the inverse of the right-tailed F distribution.
FISHER|S|x|Returns the Fisher transformation.
FISHERINV|S|y|Returns the inverse of the Fisher transformation.
FIXED|T|number, [decimals], [no_commas]|Formats a number as text with fixed decimals.
FLOOR|C|number, significance|Rounds a number down toward zero to a multiple of significance.
FLOOR.MATH|M|number, [significance], [mode]|Rounds a number down to the nearest integer or multiple of significance.
FLOOR.PRECISE|M|number, [significance]|Rounds a number down to the nearest multiple, whatever its sign.
FORECAST|C|x, known_ys, known_xs|Predicts a value along a linear trend.
FORECAST.LINEAR|S|x, known_ys, known_xs|Predicts a value along a linear trend.
FREQUENCY|S|data_array, bins_array|Counts how often values fall within ranges.
FTEST|C|array1, array2|Returns the result of an F-test.
FV|F|rate, nper, pmt, [pv], [type]|Returns the future value of an investment.
FVSCHEDULE|F|principal, schedule|Returns the future value of a principal after a series of rates.
GAMMA|S|x|Returns the gamma function value.
GAMMA.DIST|S|x, alpha, beta, cumulative|Returns the gamma distribution.
GAMMA.INV|S|probability, alpha, beta|Returns the inverse of the gamma cumulative distribution.
GAMMADIST|C|x, alpha, beta, cumulative|Returns the gamma distribution.
GAMMAINV|C|probability, alpha, beta|Returns the inverse of the gamma cumulative distribution.
GAMMALN|S|x|Returns the natural logarithm of the gamma function.
GAMMALN.PRECISE|S|x|Returns the natural logarithm of the gamma function.
GAUSS|S|z|Returns 0.5 less than the standard normal cumulative distribution.
GCD|M|number1, [number2], ...|Returns the greatest common divisor.
GEOMEAN|S|number1, [number2], ...|Returns the geometric mean.
GESTEP|E|number, [step]|Tests whether a number is at least a threshold.
GROWTH|S|known_ys, [known_xs], [new_xs], [const]|Returns values along an exponential trend.
HARMEAN|S|number1, [number2], ...|Returns the harmonic mean.
HEX2BIN|E|number, [places]|Converts a hexadecimal number to binary.
HEX2DEC|E|number|Converts a hexadecimal number to decimal.
HEX2OCT|E|number, [places]|Converts a hexadecimal number to octal.
HLOOKUP|L|lookup_value, table_array, row_index_num, [range_lookup]|Looks along the top row of a table and returns a value from a row below.
HOUR|D|serial_number|Returns the hour, 0 to 23.
HSTACK|L|array1, [array2], ...|Stacks arrays side by side.
HYPERLINK|L|link_location, [friendly_name]|Creates a link that opens a web page, a file or a place in the workbook.
HYPGEOM.DIST|S|sample_s, number_sample, population_s, number_pop, cumulative|Returns the hypergeometric distribution.
HYPGEOMDIST|C|sample_s, number_sample, population_s, number_pop|Returns the hypergeometric distribution.
IF|B|logical_test, value_if_true, [value_if_false]|Returns one value when a condition is TRUE and another when it is FALSE.
IFERROR|B|value, value_if_error|Returns another value when an expression is an error.
IFNA|B|value, value_if_na|Returns another value when an expression is #N/A.
IFS|B|logical_test1, value_if_true1, [logical_test2], [value_if_true2], ...|Returns the value for the first condition that is TRUE.
IMABS|E|inumber|Returns the absolute value of a complex number.
IMAGINARY|E|inumber|Returns the imaginary part of a complex number.
IMARGUMENT|E|inumber|Returns the argument of a complex number, in radians.
IMCONJUGATE|E|inumber|Returns the complex conjugate of a complex number.
IMCOS|E|inumber|Returns the cosine of a complex number.
IMDIV|E|inumber1, inumber2|Returns the quotient of two complex numbers.
IMEXP|E|inumber|Returns the exponential of a complex number.
IMLN|E|inumber|Returns the natural logarithm of a complex number.
IMPOWER|E|inumber, number|Raises a complex number to a power.
IMPRODUCT|E|inumber1, [inumber2], ...|Returns the product of complex numbers.
IMREAL|E|inumber|Returns the real part of a complex number.
IMSIN|E|inumber|Returns the sine of a complex number.
IMSQRT|E|inumber|Returns the square root of a complex number.
IMSUB|E|inumber1, inumber2|Returns the difference of two complex numbers.
IMSUM|E|inumber1, [inumber2], ...|Returns the sum of complex numbers.
INDEX|L|array, row_num, [column_num]|Returns the value at a row and column of a range.
INDIRECT|L|ref_text, [a1]|Returns the reference named by text.
INT|M|number|Rounds a number down to the nearest integer.
INTERCEPT|S|known_ys, known_xs|Returns where the linear regression line crosses the y axis.
IPMT|F|rate, per, nper, pv, [fv], [type]|Returns the interest part of a payment for a period.
IRR|F|values, [guess]|Returns the internal rate of return of cash flows.
ISBLANK|I|value|Returns TRUE when the value is empty.
ISERR|I|value|Returns TRUE when the value is any error but #N/A.
ISERROR|I|value|Returns TRUE when the value is any error.
ISEVEN|I|number|Returns TRUE when the number is even.
ISLOGICAL|I|value|Returns TRUE when the value is a logical value.
ISNA|I|value|Returns TRUE when the value is #N/A.
ISNONTEXT|I|value|Returns TRUE when the value is not text.
ISNUMBER|I|value|Returns TRUE when the value is a number.
ISO.CEILING|M|number, [significance]|Rounds a number up to the nearest multiple, whatever its sign.
ISODD|I|number|Returns TRUE when the number is odd.
ISPMT|F|rate, per, nper, pv|Returns the interest paid in a period of a straight-line loan.
ISTEXT|I|value|Returns TRUE when the value is text.
KURT|S|number1, [number2], ...|Returns the kurtosis of a data set.
LARGE|S|array, k|Returns the k-th largest value.
LCM|M|number1, [number2], ...|Returns the least common multiple.
LEFT|T|text, [num_chars]|Returns the first characters of text.
LEN|T|text|Returns the number of characters in text.
LINEST|S|known_ys, [known_xs], [const], [stats]|Returns the statistics of a linear trend.
LN|M|number|Returns the natural logarithm of a number.
LOG|M|number, [base]|Returns the logarithm of a number to a base.
LOG10|M|number|Returns the base-10 logarithm of a number.
LOGEST|S|known_ys, [known_xs], [const], [stats]|Returns the statistics of an exponential trend.
LOGINV|C|probability, mean, standard_dev|Returns the inverse of the lognormal cumulative distribution.
LOGNORM.DIST|S|x, mean, standard_dev, cumulative|Returns the lognormal distribution.
LOGNORM.INV|S|probability, mean, standard_dev|Returns the inverse of the lognormal cumulative distribution.
LOGNORMDIST|C|x, mean, standard_dev|Returns the cumulative lognormal distribution.
LOOKUP|L|lookup_value, lookup_vector, [result_vector]|Looks up a value in a row or column and returns the matching one.
LOWER|T|text|Converts text to lowercase.
MATCH|L|lookup_value, lookup_array, [match_type]|Returns the position of a value in a range.
MAX|S|number1, [number2], ...|Returns the largest value.
MAXA|S|value1, [value2], ...|Returns the largest value, counting text and logical values.
MAXIFS|S|max_range, criteria_range1, criteria1, [criteria_range2], [criteria2], ...|Returns the largest value among cells that meet conditions.
MDETERM|M|array|Returns the determinant of a matrix.
MEDIAN|S|number1, [number2], ...|Returns the median of the numbers.
MID|T|text, start_num, num_chars|Returns characters from the middle of text.
MIN|S|number1, [number2], ...|Returns the smallest value.
MINA|S|value1, [value2], ...|Returns the smallest value, counting text and logical values.
MINIFS|S|min_range, criteria_range1, criteria1, [criteria_range2], [criteria2], ...|Returns the smallest value among cells that meet conditions.
MINUTE|D|serial_number|Returns the minute, 0 to 59.
MINVERSE|M|array|Returns the inverse of a matrix.
MIRR|F|values, finance_rate, reinvest_rate|Returns the modified internal rate of return.
MMULT|M|array1, array2|Returns the matrix product of two arrays.
MOD|M|number, divisor|Returns the remainder after division.
MODE|C|number1, [number2], ...|Returns the most common value.
MODE.MULT|S|number1, [number2], ...|Returns every most common value, as a vertical array.
MODE.SNGL|S|number1, [number2], ...|Returns the most common value.
MONTH|D|serial_number|Returns the month, 1 to 12.
MROUND|M|number, multiple|Rounds a number to the nearest multiple.
MULTINOMIAL|M|number1, [number2], ...|Returns the multinomial of a set of numbers.
MUNIT|M|dimension|Returns the unit matrix of a size.
N|I|value|Converts a value to a number.
NA|I||Returns the error value #N/A.
NEGBINOM.DIST|S|number_f, number_s, probability_s, cumulative|Returns the negative binomial distribution.
NEGBINOMDIST|C|number_f, number_s, probability_s|Returns the negative binomial distribution.
NETWORKDAYS|D|start_date, end_date, [holidays]|Returns the number of working days between two dates.
NOMINAL|F|effect_rate, npery|Returns the nominal annual interest rate.
NORM.DIST|S|x, mean, standard_dev, cumulative|Returns the normal distribution.
NORM.INV|S|probability, mean, standard_dev|Returns the inverse of the normal cumulative distribution.
NORM.S.DIST|S|z, cumulative|Returns the standard normal distribution.
NORM.S.INV|S|probability|Returns the inverse of the standard normal cumulative distribution.
NORMDIST|C|x, mean, standard_dev, cumulative|Returns the normal distribution.
NORMINV|C|probability, mean, standard_dev|Returns the inverse of the normal cumulative distribution.
NORMSDIST|C|z|Returns the standard normal cumulative distribution.
NORMSINV|C|probability|Returns the inverse of the standard normal cumulative distribution.
NOT|B|logical|Reverses a logical value.
NOW|D||Returns the current date and time.
NPER|F|rate, pmt, pv, [fv], [type]|Returns the number of periods of an investment.
NPV|F|rate, value1, [value2], ...|Returns the net present value of cash flows at a discount rate.
NUMBERVALUE|T|text, [decimal_separator], [group_separator]|Converts text to a number whatever the locale.
OCT2BIN|E|number, [places]|Converts an octal number to binary.
OCT2DEC|E|number|Converts an octal number to decimal.
OCT2HEX|E|number, [places]|Converts an octal number to hexadecimal.
ODD|M|number|Rounds a number up to the nearest odd integer.
OFFSET|L|reference, rows, cols, [height], [width]|Returns a reference offset from a starting reference.
OR|B|logical1, [logical2], ...|Returns TRUE when any argument is TRUE.
PDURATION|F|rate, pv, fv|Returns the periods an investment needs to reach a value.
PEARSON|S|array1, array2|Returns the Pearson correlation coefficient.
PERCENTILE|C|array, k|Returns the k-th percentile of values.
PERCENTILE.EXC|S|array, k|Returns the k-th percentile, k between 0 and 1 exclusive.
PERCENTILE.INC|S|array, k|Returns the k-th percentile, k between 0 and 1 inclusive.
PERCENTRANK|C|array, x, [significance]|Returns the rank of a value as a percentage of a data set.
PERCENTRANK.EXC|S|array, x, [significance]|Returns the percentage rank of a value, 0 and 1 exclusive.
PERCENTRANK.INC|S|array, x, [significance]|Returns the percentage rank of a value, 0 and 1 inclusive.
PERMUT|S|number, number_chosen|Returns the number of permutations.
PERMUTATIONA|S|number, number_chosen|Returns the number of permutations with repetitions.
PHI|S|x|Returns the standard normal density function.
PI|M||Returns the value of pi.
PMT|F|rate, nper, pv, [fv], [type]|Returns the periodic payment of a loan.
POISSON|C|x, mean, cumulative|Returns the Poisson distribution.
POISSON.DIST|S|x, mean, cumulative|Returns the Poisson distribution.
POWER|M|number, power|Returns a number raised to a power.
PPMT|F|rate, per, nper, pv, [fv], [type]|Returns the principal part of a payment for a period.
PRODUCT|M|number1, [number2], ...|Multiplies its arguments.
PROPER|T|text|Capitalises the first letter of each word.
PV|F|rate, nper, pmt, [fv], [type]|Returns the present value of an investment.
QUARTILE|C|array, quart|Returns a quartile of a data set.
QUARTILE.EXC|S|array, quart|Returns a quartile, percentiles between 0 and 1 exclusive.
QUARTILE.INC|S|array, quart|Returns a quartile, percentiles between 0 and 1 inclusive.
QUOTIENT|M|numerator, denominator|Returns the integer part of a division.
RADIANS|M|angle|Converts degrees to radians.
RAND|M||Returns a random number from 0 up to 1.
RANDARRAY|M|[rows], [columns], [min], [max], [whole_number]|Returns an array of random numbers.
RANDBETWEEN|M|bottom, top|Returns a random integer between two numbers.
RANK|C|number, ref, [order]|Returns the rank of a number in a list.
RANK.AVG|S|number, ref, [order]|Returns the rank of a number, averaging ties.
RANK.EQ|S|number, ref, [order]|Returns the rank of a number, ties sharing the top rank.
RATE|F|nper, pmt, pv, [fv], [type], [guess]|Returns the interest rate per period of an annuity.
REPLACE|T|old_text, start_num, num_chars, new_text|Replaces characters at a position in text.
REPT|T|text, number_times|Repeats text a number of times.
RIGHT|T|text, [num_chars]|Returns the last characters of text.
ROMAN|M|number, [form]|Converts a number to a Roman numeral, as text.
ROUND|M|number, num_digits|Rounds a number to a number of digits.
ROUNDDOWN|M|number, num_digits|Rounds a number down, toward zero.
ROUNDUP|M|number, num_digits|Rounds a number up, away from zero.
ROW|L|[reference]|Returns the row number of a reference.
ROWS|L|array|Returns the number of rows in a reference or array.
RRI|F|nper, pv, fv|Returns the equivalent interest rate for the growth of an investment.
RSQ|S|known_ys, known_xs|Returns the square of the Pearson correlation coefficient.
SEARCH|T|find_text, within_text, [start_num]|Finds text within text, ignoring case, with wildcards.
SEC|M|number|Returns the secant of an angle.
SECH|M|number|Returns the hyperbolic secant of a number.
SECOND|D|serial_number|Returns the second, 0 to 59.
SEQUENCE|M|rows, [columns], [start], [step]|Returns a sequence of numbers.
SIGN|M|number|Returns the sign of a number: 1, 0 or -1.
SIN|M|number|Returns the sine of an angle.
SINH|M|number|Returns the hyperbolic sine of a number.
SKEW|S|number1, [number2], ...|Returns the skewness of a distribution.
SKEW.P|S|number1, [number2], ...|Returns the skewness of a population.
SLN|F|cost, salvage, life|Returns straight-line depreciation for one period.
SLOPE|S|known_ys, known_xs|Returns the slope of the linear regression line.
SMALL|S|array, k|Returns the k-th smallest value.
SORT|L|array, [sort_index], [sort_order], [by_col]|Sorts the contents of an array.
SORTBY|L|array, by_array1, [sort_order1], [by_array2], [sort_order2], ...|Sorts an array by the values of other arrays.
SQRT|M|number|Returns the positive square root.
SQRTPI|M|number|Returns the square root of a number times pi.
STANDARDIZE|S|x, mean, standard_dev|Returns a normalised value.
STDEV|C|number1, [number2], ...|Estimates standard deviation from a sample.
STDEV.P|S|number1, [number2], ...|Returns the standard deviation of a whole population.
STDEV.S|S|number1, [number2], ...|Estimates standard deviation from a sample.
STDEVA|S|value1, [value2], ...|Estimates standard deviation from a sample, counting text and logical values.
STDEVP|C|number1, [number2], ...|Returns the standard deviation of a whole population.
STDEVPA|S|value1, [value2], ...|Returns population standard deviation, counting text and logical values.
STEYX|S|known_ys, known_xs|Returns the standard error of predicted y values.
SUBSTITUTE|T|text, old_text, new_text, [instance_num]|Replaces existing text with new text.
SUBTOTAL|M|function_num, ref1, [ref2], ...|Returns a subtotal that ignores other subtotals.
SUM|M|number1, [number2], ...|Adds its arguments.
SUMIF|M|range, criteria, [sum_range]|Adds the cells that meet one condition.
SUMIFS|M|sum_range, criteria_range1, criteria1, [criteria_range2], [criteria2], ...|Adds the cells that meet several conditions.
SUMPRODUCT|M|array1, [array2], ...|Returns the sum of the products of matching items.
SUMSQ|M|number1, [number2], ...|Returns the sum of the squares of its arguments.
SUMX2MY2|M|array_x, array_y|Returns the sum of the differences of squares of two arrays.
SUMX2PY2|M|array_x, array_y|Returns the sum of the sums of squares of two arrays.
SUMXMY2|M|array_x, array_y|Returns the sum of squares of differences of two arrays.
SYD|F|cost, salvage, life, per|Returns sum-of-years' digits depreciation for a period.
T|T|value|Returns the text a value holds, or empty text.
T.DIST|S|x, deg_freedom, cumulative|Returns the left-tailed Student's t-distribution.
T.DIST.2T|S|x, deg_freedom|Returns the two-tailed Student's t-distribution.
T.DIST.RT|S|x, deg_freedom|Returns the right-tailed Student's t-distribution.
T.INV|S|probability, deg_freedom|Returns the left-tailed inverse of the Student's t-distribution.
T.INV.2T|S|probability, deg_freedom|Returns the two-tailed inverse of the Student's t-distribution.
T.TEST|S|array1, array2, tails, type|Returns the probability from a Student's t-test.
TAKE|L|array, rows, [columns]|Returns rows or columns from the start or end of an array.
TAN|M|number|Returns the tangent of an angle.
TANH|M|number|Returns the hyperbolic tangent of a number.
TDIST|C|x, deg_freedom, tails|Returns the Student's t-distribution.
TEXT|T|value, format_text|Formats a number as text with a number format.
TEXTAFTER|T|text, delimiter, [instance_num], [match_mode], [match_end], [if_not_found]|Returns the text after a delimiter.
TEXTBEFORE|T|text, delimiter, [instance_num], [match_mode], [match_end], [if_not_found]|Returns the text before a delimiter.
TEXTJOIN|T|delimiter, ignore_empty, text1, [text2], ...|Joins text items with a delimiter.
TEXTSPLIT|T|text, col_delimiter, [row_delimiter], [ignore_empty], [match_mode], [pad_with]|Splits text into rows and columns at delimiters.
TIME|D|hour, minute, second|Returns the serial number of a time.
TIMEVALUE|D|time_text|Converts a time written as text to a serial number.
TINV|C|probability, deg_freedom|Returns the two-tailed inverse of the Student's t-distribution.
TOCOL|L|array, [ignore], [scan_by_column]|Returns an array as one column.
TODAY|D||Returns the current date.
TOROW|L|array, [ignore], [scan_by_column]|Returns an array as one row.
TRANSPOSE|L|array|Swaps the rows and columns of an array.
TREND|S|known_ys, [known_xs], [new_xs], [const]|Returns values along a linear trend.
TRIM|T|text|Removes extra spaces from text.
TRIMMEAN|S|array, percent|Returns the mean of the interior of a data set.
TRUE|B||Returns the logical value TRUE.
TRUNC|M|number, [num_digits]|Truncates a number to an integer or some digits.
TTEST|C|array1, array2, tails, type|Returns the probability from a Student's t-test.
UNICHAR|T|number|Returns the Unicode character of a code.
UNICODE|T|text|Returns the code of the first character of text.
UNIQUE|L|array, [by_col], [exactly_once]|Returns the unique values of a list.
UPPER|T|text|Converts text to uppercase.
VALUE|T|text|Converts text that looks like a number to a number.
VALUETOTEXT|T|value, [format]|Returns a value as text.
VAR|C|number1, [number2], ...|Estimates variance from a sample.
VAR.P|S|number1, [number2], ...|Returns the variance of a whole population.
VAR.S|S|number1, [number2], ...|Estimates variance from a sample.
VARA|S|value1, [value2], ...|Estimates variance from a sample, counting text and logical values.
VARP|C|number1, [number2], ...|Returns the variance of a whole population.
VARPA|S|value1, [value2], ...|Returns population variance, counting text and logical values.
VLOOKUP|L|lookup_value, table_array, col_index_num, [range_lookup]|Looks down the first column of a table and returns a value from a column to the right.
VSTACK|L|array1, [array2], ...|Stacks arrays one above another.
WEEKDAY|D|serial_number, [return_type]|Returns the day of the week as a number.
WEIBULL|C|x, alpha, beta, cumulative|Returns the Weibull distribution.
WEIBULL.DIST|S|x, alpha, beta, cumulative|Returns the Weibull distribution.
WORKDAY|D|start_date, days, [holidays]|Returns the date some working days away.
WRAPCOLS|L|vector, wrap_count, [pad_with]|Wraps a row or column into columns.
WRAPROWS|L|vector, wrap_count, [pad_with]|Wraps a row or column into rows.
XIRR|F|values, dates, [guess]|Returns the internal rate of return of irregular cash flows.
XLOOKUP|L|lookup_value, lookup_array, return_array, [if_not_found], [match_mode], [search_mode]|Looks up a value and returns the matching item from another range.
XMATCH|L|lookup_value, lookup_array, [match_mode], [search_mode]|Returns the position of a value in an array.
XNPV|F|rate, values, dates|Returns the net present value of irregular cash flows.
XOR|B|logical1, [logical2], ...|Returns TRUE when an odd number of arguments are TRUE.
YEAR|D|serial_number|Returns the year of a date.
Z.TEST|S|array, x, [sigma]|Returns the one-tailed P-value of a z-test.
ZTEST|C|array, x, [sigma]|Returns the one-tailed P-value of a z-test.
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_engine_function_is_described_and_nothing_else_is() {
        let ours: Vec<&str> = all().iter().map(|f| f.name).collect();
        assert_eq!(ours, aos_core::formula::FUNCTIONS.to_vec());
        assert!(all().iter().all(|f| !f.description.is_empty() && !f.description.contains('\u{2014}')));
    }

    #[test]
    fn argument_counts_are_the_ones_the_parser_accepts() {
        let call = |name: &str, n: usize| aos_core::formula::check(&format!("{name}({})", vec!["1"; n].join(",")));
        for f in all() {
            let least = f.required();
            assert!(call(f.name, least).is_ok(), "{} takes {least}", f.name);
            if least > 0 {
                assert!(call(f.name, least - 1).is_err(), "{} needs {least}", f.name);
            }
            if f.variadic {
                assert!(call(f.name, f.params.len() + 2).is_ok(), "{} repeats", f.name);
            } else {
                assert!(call(f.name, f.params.len()).is_ok(), "{} takes {}", f.name, f.params.len());
                assert!(call(f.name, f.params.len() + 1).is_err(), "{} stops at {}", f.name, f.params.len());
            }
        }
    }

    #[test]
    fn a_repeating_group_comes_round_again() {
        let sumifs = get("sumifs").unwrap();
        assert_eq!(sumifs.signature(), "SUMIFS(sum_range, criteria_range1, criteria1, [criteria_range2], [criteria2], ...)");
        assert_eq!(sumifs.param_for(4), Some(4));
        assert_eq!(sumifs.param_for(5), Some(3));
        assert_eq!(sumifs.param_for(6), Some(4));
        let sum = get("SUM").unwrap();
        assert_eq!(sum.param_for(7), Some(1));
        assert_eq!(get("ROUND").unwrap().param_for(2), None);
        assert_eq!(get("_xlfn.XLOOKUP").map(|f| f.name), Some("XLOOKUP"));
    }
}
