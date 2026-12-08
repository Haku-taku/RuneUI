use crate::value::specified::LengthPercentage as Calculation;
use cssparser::{Parser, Token};

use super::{PResult, Position, expect_exhausted, skip_whitespace, token_start};

pub(super) enum Numeric {
    Number(f32),
    Px(f32),
    Percentage(f32),
    Em(f32),
    Rem(f32),
    LengthPercentage(Calculation),
}

impl Numeric {
    fn value(&self) -> Option<f32> {
        match self {
            Self::Number(value)
            | Self::Px(value)
            | Self::Percentage(value)
            | Self::Em(value)
            | Self::Rem(value) => Some(*value),
            Self::LengthPercentage(_) => None,
        }
    }

    fn with_value(self, value: f32, start: Position) -> PResult<Self> {
        if !value.is_finite() {
            return Err(start.failure("non-finite math results are not in the subset"));
        }
        Ok(match self {
            Self::Number(_) => Self::Number(value),
            Self::Px(_) => Self::Px(value),
            Self::Percentage(_) => Self::Percentage(value),
            Self::Em(_) => Self::Em(value),
            Self::Rem(_) => Self::Rem(value),
            Self::LengthPercentage(_) => return Err(start.failure("expected constant math")),
        })
    }

    fn compatible(&self, other: &Self, start: Position) -> PResult<()> {
        match (self, other) {
            (Self::Number(_), Self::Number(_)) => Ok(()),
            (Self::Number(_), _) | (_, Self::Number(_)) => {
                Err(start.failure("incompatible math dimensions"))
            }
            _ => Ok(()),
        }
    }

    fn same_unit_values(&self, other: &Self) -> Option<(f32, f32)> {
        match (self, other) {
            (Self::Number(left), Self::Number(right))
            | (Self::Px(left), Self::Px(right))
            | (Self::Percentage(left), Self::Percentage(right))
            | (Self::Em(left), Self::Em(right))
            | (Self::Rem(left), Self::Rem(right)) => Some((*left, *right)),
            _ => None,
        }
    }

    fn calculation(self, start: Position) -> PResult<Calculation> {
        match self {
            Self::Px(value) => Ok(Calculation::Px(value)),
            Self::Percentage(value) => Ok(Calculation::Pct(value)),
            Self::Em(value) => Ok(Calculation::Em(value)),
            Self::Rem(value) => Ok(Calculation::Rem(value)),
            Self::LengthPercentage(value) => Ok(value),
            Self::Number(_) => Err(start.failure("expected length-percentage math")),
        }
    }

    fn add(self, other: Self, subtract: bool, start: Position) -> PResult<Self> {
        self.compatible(&other, start)?;
        if let Some((left, right)) = self.same_unit_values(&other) {
            return self.with_value(if subtract { left - right } else { left + right }, start);
        }
        let right = if subtract {
            other.scaled(-1.0, start)?
        } else {
            other
        };
        Ok(Self::LengthPercentage(
            self.calculation(start)?.plus(right.calculation(start)?),
        ))
    }

    fn scaled(self, factor: f32, start: Position) -> PResult<Self> {
        if !factor.is_finite() {
            return Err(start.failure("non-finite math results are not in the subset"));
        }
        match self {
            Self::LengthPercentage(value) => Ok(Self::LengthPercentage(value.scaled(factor))),
            value => {
                let Some(number) = value.value() else {
                    return Err(start.failure("expected constant math"));
                };
                value.with_value(number * factor, start)
            }
        }
    }

    fn extremum(self, other: Self, minimum: bool, start: Position) -> PResult<Self> {
        self.compatible(&other, start)?;
        if let Some((left, right)) = self.same_unit_values(&other) {
            return self.with_value(
                if minimum {
                    left.min(right)
                } else {
                    left.max(right)
                },
                start,
            );
        }
        let left = self.calculation(start)?;
        let right = other.calculation(start)?;
        Ok(Self::LengthPercentage(if minimum {
            left.minimum(right)
        } else {
            left.maximum(right)
        }))
    }

    fn multiply(self, other: Self, divide: bool, start: Position) -> PResult<Self> {
        if divide {
            return match other {
                Self::Number(divisor) if divisor != 0.0 => match self.value() {
                    Some(value) => self.with_value(value / divisor, start),
                    None => self.scaled(1.0 / divisor, start),
                },
                Self::Number(_) => Err(start.failure("division by zero is not in the subset")),
                _ => Err(start.failure("math division requires a number divisor")),
            };
        }
        match (self, other) {
            (Self::Number(number), value) | (value, Self::Number(number)) => {
                value.scaled(number, start)
            }
            _ => Err(start.failure("math multiplication requires a number operand")),
        }
    }
}

pub(super) fn parse(input: &mut Parser<'_>) -> PResult<Option<Numeric>> {
    let Ok(name) = input.try_parse(|input| input.expect_function().cloned()) else {
        return Ok(None);
    };
    function(input, &name).map(Some)
}

fn function(input: &mut Parser<'_>, name: &str) -> PResult<Numeric> {
    let start = Position::of(input);
    match name.to_ascii_lowercase().as_str() {
        "calc" => input.parse_nested_block(sum),
        "min" | "max" => {
            let minimum = name.eq_ignore_ascii_case("min");
            input.parse_nested_block(|input| {
                let mut result = sum(input)?;
                while input.try_parse(|input| input.expect_comma()).is_ok() {
                    let next = sum(input)?;
                    result = result.extremum(next, minimum, start)?;
                }
                Ok(result)
            })
        }
        "clamp" => input.parse_nested_block(|input| {
            let lower = sum(input)?;
            input.expect_comma()?;
            let preferred = sum(input)?;
            input.expect_comma()?;
            let upper = sum(input)?;
            lower.compatible(&preferred, start)?;
            lower.compatible(&upper, start)?;
            if let (Some((low, value)), Some((_, high))) = (
                lower.same_unit_values(&preferred),
                lower.same_unit_values(&upper),
            ) {
                return lower.with_value(low.max(value.min(high)), start);
            }
            Ok(Numeric::LengthPercentage(Calculation::clamp(
                lower.calculation(start)?,
                preferred.calculation(start)?,
                upper.calculation(start)?,
            )))
        }),
        "var" => Err(start.failure("variables inside math require deferred substitution")),
        _ => Err(start.failure(format!("unsupported math function `{name}()`"))),
    }
}

fn sum(input: &mut Parser<'_>) -> PResult<Numeric> {
    let mut result = product(input)?;
    loop {
        let state = input.state();
        let before = skip_whitespace(input);
        let start = Position::of(input);
        let subtract = match input.next_including_whitespace() {
            Ok(Token::Delim('+')) => false,
            Ok(Token::Delim('-')) => true,
            _ => {
                input.reset(&state);
                return Ok(result);
            }
        };
        if !before || !skip_whitespace(input) {
            return Err(start.failure("math `+` and `-` require whitespace on both sides"));
        }
        result = result.add(product(input)?, subtract, start)?;
    }
}

fn product(input: &mut Parser<'_>) -> PResult<Numeric> {
    let mut result = operand(input)?;
    loop {
        let state = input.state();
        let start = token_start(input);
        let divide = match input.next() {
            Ok(Token::Delim('*')) => false,
            Ok(Token::Delim('/')) => true,
            _ => {
                input.reset(&state);
                return Ok(result);
            }
        };
        result = result.multiply(operand(input)?, divide, start)?;
    }
}

fn operand(input: &mut Parser<'_>) -> PResult<Numeric> {
    let start = token_start(input);
    let value = match input.next() {
        Ok(Token::Number { value, .. }) => Numeric::Number(*value),
        Ok(Token::Percentage { unit_value, .. }) => Numeric::Percentage(unit_value * 100.0),
        Ok(Token::Dimension { value, unit, .. }) if unit.eq_ignore_ascii_case("px") => {
            Numeric::Px(*value)
        }
        Ok(Token::Dimension { value, unit, .. }) if unit.eq_ignore_ascii_case("em") => {
            Numeric::Em(*value)
        }
        Ok(Token::Dimension { value, unit, .. }) if unit.eq_ignore_ascii_case("rem") => {
            Numeric::Rem(*value)
        }
        Ok(Token::Dimension { unit, .. }) => {
            return Err(start.failure(format!("math unit `{unit}` is not in the subset")));
        }
        Ok(Token::Function(name)) => {
            let name = name.clone();
            return function(input, &name);
        }
        Ok(Token::ParenthesisBlock) => {
            return input.parse_nested_block(|input| {
                let value = sum(input)?;
                expect_exhausted(input, "math parentheses")?;
                Ok(value)
            });
        }
        _ => return Err(start.failure("expected a finite number, px length or percentage in math")),
    };
    let Some(number) = value.value() else {
        return Err(start.failure("expected a math leaf"));
    };
    value.with_value(number, start)
}
