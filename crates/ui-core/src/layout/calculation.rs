use std::sync::Arc;

use smallvec::SmallVec;

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub enum CalculationOperation {
    Px(f32),
    Percentage(f32),
    Add,
    Scale(f32),
    Min,
    Max,
    Clamp,
}

use CalculationOperation as Operation;

/// An immutable computed length expression, independent of CSS and font units.
#[derive(Clone, Debug, PartialEq)]
pub struct Calculation {
    operations: Arc<[Operation]>,
    percentage: bool,
}

impl Calculation {
    #[doc(hidden)]
    pub fn operations(&self) -> &[CalculationOperation] {
        &self.operations
    }

    /// A pixel-valued leaf.
    pub fn px(value: f32) -> Self {
        Self {
            operations: Arc::from([Operation::Px(value)]),
            percentage: false,
        }
    }

    /// A percentage-valued leaf, using 100 for the whole basis.
    pub fn percentage(value: f32) -> Self {
        Self {
            operations: Arc::from([Operation::Percentage(value)]),
            percentage: true,
        }
    }

    /// The sum of two lengths.
    pub fn plus(self, other: Self) -> Self {
        self.combine(other, Operation::Add)
    }

    /// Multiply every value of this calculation by a dimensionless factor.
    pub fn scaled(self, factor: f32) -> Self {
        let mut operations = self.operations.to_vec();
        operations.push(Operation::Scale(factor));
        Self {
            operations: operations.into(),
            percentage: self.percentage,
        }
    }

    /// The smaller length after resolving the percentage basis.
    pub fn minimum(self, other: Self) -> Self {
        self.combine(other, Operation::Min)
    }

    /// The larger length after resolving the percentage basis.
    pub fn maximum(self, other: Self) -> Self {
        self.combine(other, Operation::Max)
    }

    /// Clamp a preferred length, with the lower bound winning if bounds cross.
    pub fn clamp(lower: Self, preferred: Self, upper: Self) -> Self {
        let mut operations = Vec::with_capacity(
            lower.operations.len() + preferred.operations.len() + upper.operations.len() + 1,
        );
        operations.extend_from_slice(&lower.operations);
        operations.extend_from_slice(&preferred.operations);
        operations.extend_from_slice(&upper.operations);
        operations.push(Operation::Clamp);
        Self {
            operations: operations.into(),
            percentage: lower.percentage || preferred.percentage || upper.percentage,
        }
    }

    /// Whether evaluation needs a definite percentage basis.
    pub fn depends_on_percentage(&self) -> bool {
        self.percentage
    }

    /// Resolve at used-value time; an absent or non-finite basis stays unresolved.
    pub fn resolve(&self, basis: Option<f32>) -> Option<f32> {
        let basis = if self.percentage {
            basis.filter(|value| value.is_finite())?
        } else {
            0.0
        };
        let value = self.evaluate(basis);
        value.is_finite().then_some(value)
    }

    fn evaluate(&self, basis: f32) -> f32 {
        let mut stack: SmallVec<[f32; 8]> = SmallVec::new();
        for operation in self.operations.iter() {
            let value = match operation {
                Operation::Px(value) => *value,
                Operation::Percentage(value) => basis * (*value / 100.0),
                Operation::Scale(factor) => match stack.pop() {
                    Some(value) => value * factor,
                    None => return f32::NAN,
                },
                Operation::Add | Operation::Min | Operation::Max => {
                    let (Some(right), Some(left)) = (stack.pop(), stack.pop()) else {
                        return f32::NAN;
                    };
                    match operation {
                        Operation::Add => left + right,
                        Operation::Min => left.min(right),
                        Operation::Max => left.max(right),
                        _ => unreachable!(),
                    }
                }
                Operation::Clamp => {
                    let (Some(upper), Some(preferred), Some(lower)) =
                        (stack.pop(), stack.pop(), stack.pop())
                    else {
                        return f32::NAN;
                    };
                    lower.max(preferred.min(upper))
                }
            };
            if !value.is_finite() {
                return f32::NAN;
            }
            stack.push(value);
        }
        stack.pop().unwrap_or(f32::NAN)
    }

    fn combine(self, other: Self, operation: Operation) -> Self {
        let mut operations = Vec::with_capacity(self.operations.len() + other.operations.len() + 1);
        operations.extend_from_slice(&self.operations);
        operations.extend_from_slice(&other.operations);
        operations.push(operation);
        Self {
            operations: operations.into(),
            percentage: self.percentage || other.percentage,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_calculation_keeps_its_basis_until_used_value_time() {
        let width = Calculation::clamp(
            Calculation::px(80.0),
            Calculation::percentage(100.0).plus(Calculation::px(-20.0)),
            Calculation::px(300.0),
        );
        assert_eq!(width.resolve(None), None);
        assert_eq!(width.resolve(Some(f32::INFINITY)), None);
        assert_eq!(width.resolve(Some(200.0)), Some(180.0));
        assert_eq!(width.resolve(Some(60.0)), Some(80.0));
        assert_eq!(width.resolve(Some(500.0)), Some(300.0));
        let constant = Calculation::px(10.0).plus(Calculation::px(5.0)).scaled(2.0);
        assert_eq!(constant.resolve(None), Some(30.0));
        assert_eq!(
            Calculation::clamp(
                Calculation::px(20.0),
                Calculation::px(16.0),
                Calculation::px(12.0)
            )
            .resolve(None),
            Some(20.0)
        );
    }
}
