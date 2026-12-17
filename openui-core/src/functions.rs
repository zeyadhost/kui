//! Pure value calls. The parser separates these from executable action steps.
use crate::diagnostic::Budget;
use crate::{Diagnostic, ErrorCode, Value};
use alloc::{string::String, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Function {
    Upper,
    Lower,
    Len,
    Round,
    Join,
    Contains,
}

impl Function {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "Upper" => Self::Upper,
            "Lower" => Self::Lower,
            "Len" => Self::Len,
            "Round" => Self::Round,
            "Join" => Self::Join,
            "Contains" => Self::Contains,
            _ => return None,
        })
    }

    pub(crate) fn check(self, count: usize) -> Result<(), Diagnostic> {
        let valid = match self {
            Self::Upper | Self::Lower | Self::Len => count == 1,
            Self::Round => matches!(count, 1 | 2),
            Self::Join | Self::Contains => count == 2,
        };
        valid.then_some(()).ok_or(Diagnostic::new(
            ErrorCode::WrongArity,
            "wrong function argument count",
        ))
    }

    pub(crate) fn apply(
        self,
        mut args: Vec<Value>,
        budget: &mut Budget,
    ) -> Result<Value, Diagnostic> {
        use Value::{Array, Bool, Num, Str};
        match (self, args.as_slice()) {
            (Self::Upper, [Str(s)]) => case(s.chars().flat_map(char::to_uppercase), budget),
            (Self::Lower, [Str(s)]) => case(s.chars().flat_map(char::to_lowercase), budget),
            (Self::Len, [Str(s)]) => Ok(Num(s.chars().count() as f64)),
            (Self::Len, [Array(items)]) => Ok(Num(items.len() as f64)),
            (Self::Contains, [Str(s), Str(part)]) => Ok(Bool(s.contains(part.as_str()))),
            (Self::Contains, [Array(items), needle]) => Ok(Bool(items.contains(needle))),
            (Self::Round, [_, rest @ ..]) => {
                let places = match rest {
                    [] | [Value::Null] => 0,
                    [Num(n)] if (0.0..=15.0).contains(n) && *n == (*n as u32) as f64 => *n as u32,
                    _ => return Err(Diagnostic::syntax("expected 0 to 15 decimal places")),
                };
                let factor = 10u64.pow(places) as f64;
                // Reuse a numeric array rather than expanding it a second time.
                let mut value = args.swap_remove(0);
                let numbers = match &mut value {
                    Array(items) => items.as_mut_slice(),
                    scalar => core::slice::from_mut(scalar),
                };
                for item in numbers {
                    let Num(n) = item else {
                        return Err(Diagnostic::syntax("expected a number or numeric list"));
                    };
                    if !n.is_finite() {
                        return Err(Diagnostic::syntax("expected a finite number"));
                    }
                    // Scaling an exact integer can lose low bits before division.
                    if libm::trunc(*n) != *n {
                        let scaled = n.abs() * factor;
                        // Beyond the mantissa's precision, a decimal step is
                        // smaller than the spacing of adjacent input values.
                        if scaled >= (1u64 << f64::MANTISSA_DIGITS) as f64 {
                            continue;
                        }
                        let mut rounded = libm::round(scaled);
                        // Multiplication can round up to a false midpoint.
                        // FMA recovers the signed residual in one rounding.
                        if rounded - scaled == 0.5 && libm::fma(n.abs(), factor, -scaled) < 0.0 {
                            rounded -= 1.0;
                        }
                        *n = libm::copysign(rounded / factor, *n);
                    }
                }
                Ok(value)
            }
            (Self::Join, [Array(items), Str(separator)]) => {
                // A single separator expression can expand hundreds of times.
                let mut size = separator
                    .len()
                    .saturating_mul(items.len().saturating_sub(1));
                for item in items {
                    let Str(s) = item else {
                        return Err(Diagnostic::syntax("expected a list of strings"));
                    };
                    size = size.saturating_add(s.len());
                }
                budget.output(size)?;
                let mut result = String::with_capacity(size);
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        result.push_str(separator);
                    }
                    if let Str(s) = item {
                        result.push_str(s);
                    }
                }
                Ok(Str(result))
            }
            _ => Err(Diagnostic::syntax("wrong function argument type")),
        }
    }
}

fn case(chars: impl Iterator<Item = char>, budget: &mut Budget) -> Result<Value, Diagnostic> {
    let mut result = String::new();
    for ch in chars {
        budget.output(ch.len_utf8())?;
        result.push(ch);
    }
    Ok(Value::Str(result))
}
