use crate::expression::Expression;
use crate::expression::grouped::Grouped;
use crate::expression::operators::And;
use crate::expression_methods::*;
use crate::sql_types::Bool;

/// This method is used by `FindDsl` to work with tuples. Because we cannot
/// express this without specialization or overlapping impls, it is brute force
/// implemented on columns in the `column!` macro.
#[doc(hidden)]
pub trait EqAll<Rhs> {
    type Output: Expression<SqlType = Bool>;

    fn eq_all(self, rhs: Rhs) -> Self::Output;
}

/// Recursive `EqAll` over nested tuples, reached from flat tuples through `NestTuple`.
#[doc(hidden)]
pub trait NestedEqAll<Rhs> {
    type Output: Expression<SqlType = Bool>;

    fn nested_eq_all(self, rhs: Rhs) -> Self::Output;
}

impl<L: EqAll<R>, R> NestedEqAll<(R,)> for (L,) {
    type Output = L::Output;

    fn nested_eq_all(self, rhs: (R,)) -> Self::Output {
        self.0.eq_all(rhs.0)
    }
}

impl<L, LTail, R, RTail> NestedEqAll<(R, RTail)> for (L, LTail)
where
    L: EqAll<R>,
    LTail: NestedEqAll<RTail>,
{
    type Output = Grouped<And<L::Output, LTail::Output>>;

    fn nested_eq_all(self, rhs: (R, RTail)) -> Self::Output {
        self.0.eq_all(rhs.0).and(self.1.nested_eq_all(rhs.1))
    }
}

impl<L, R> EqAll<R> for L
where
    L: tuplities::NestTuple,
    R: tuplities::NestTuple,
    L::Nested: NestedEqAll<R::Nested>,
{
    type Output = <L::Nested as NestedEqAll<R::Nested>>::Output;

    fn eq_all(self, rhs: R) -> Self::Output {
        self.nest().nested_eq_all(rhs.nest())
    }
}
