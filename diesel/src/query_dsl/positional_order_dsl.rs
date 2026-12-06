use crate::QueryResult;
use crate::backend::{Backend, DieselReserveSpecialization};
use crate::expression::Expression;
use crate::expression::helper_types::{Asc, Desc};
use crate::query_builder::{AstPass, QueryFragment, QueryId};
use alloc::string::ToString;

/// The `positional_order_by` method
///
/// This trait is not yet part of Diesel's public API. It may change in the
/// future without a major version bump.
///
/// This trait exists as a stop-gap for users who need to order by column position
/// in their queries, so that they are not forced to drop entirely to raw SQL. The
/// arguments to `positional_order_by` are not checked, nor is the select statement
/// forced to be valid.
pub trait PositionalOrderDsl<Expr: IntoPositionalOrderExpr> {
    /// The type returned by `.positional_order_by`
    type Output;

    /// See the trait documentation.
    fn positional_order_by(self, expr: Expr) -> Self::Output;
}

pub trait PositionalOrderExpr: Expression {}

impl PositionalOrderExpr for OrderColumn {}
impl<T: PositionalOrderExpr> PositionalOrderExpr for Asc<T> {}
impl<T: PositionalOrderExpr> PositionalOrderExpr for Desc<T> {}

pub trait IntoPositionalOrderExpr {
    type Output: PositionalOrderExpr;

    fn into_positional_expr(self) -> Self::Output;
}

impl IntoPositionalOrderExpr for u32 {
    type Output = OrderColumn;

    fn into_positional_expr(self) -> Self::Output {
        self.into()
    }
}
impl<T: PositionalOrderExpr> IntoPositionalOrderExpr for Asc<T> {
    type Output = Asc<T>;

    fn into_positional_expr(self) -> Self::Output {
        self
    }
}
impl<T: PositionalOrderExpr> IntoPositionalOrderExpr for Desc<T> {
    type Output = Desc<T>;

    fn into_positional_expr(self) -> Self::Output {
        self
    }
}

#[derive(Debug, Clone, Copy)]
pub struct OrderColumn(pub u32);

impl QueryId for OrderColumn {
    type QueryId = ();

    // it's not safe to cache by type id
    // as we inline a dynamic value (the offset) directly
    // into the SQL
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl Expression for OrderColumn {
    type SqlType = crate::sql_types::Integer;
}

impl<DB> QueryFragment<DB> for OrderColumn
where
    DB: Backend + DieselReserveSpecialization,
{
    fn walk_ast<'b>(&'b self, mut pass: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        // unfortunally binds are not supported in this position
        pass.push_sql(&self.0.to_string());
        Ok(())
    }
}

impl From<u32> for OrderColumn {
    fn from(order: u32) -> Self {
        OrderColumn(order)
    }
}

use self::nested::{NestedIntoPositionalOrderExpr, NestedPositionalOrderExpr};

mod nested {
    use super::{IntoPositionalOrderExpr, PositionalOrderExpr};

    /// Nested tuple of positional order expressions.
    pub trait NestedPositionalOrderExpr {}

    impl<H: PositionalOrderExpr> NestedPositionalOrderExpr for (H,) {}

    impl<H: PositionalOrderExpr, T: NestedPositionalOrderExpr> NestedPositionalOrderExpr for (H, T) {}

    /// Nested tuple converting element-wise into positional order expressions.
    pub trait NestedIntoPositionalOrderExpr {
        type Output;

        fn nested_into_positional_expr(self) -> Self::Output;
    }

    impl<H: IntoPositionalOrderExpr> NestedIntoPositionalOrderExpr for (H,) {
        type Output = (H::Output,);

        fn nested_into_positional_expr(self) -> Self::Output {
            (self.0.into_positional_expr(),)
        }
    }

    impl<H, T> NestedIntoPositionalOrderExpr for (H, T)
    where
        H: IntoPositionalOrderExpr,
        T: NestedIntoPositionalOrderExpr,
    {
        type Output = (H::Output, T::Output);

        fn nested_into_positional_expr(self) -> Self::Output {
            (
                self.0.into_positional_expr(),
                self.1.nested_into_positional_expr(),
            )
        }
    }
}

macro_rules! impl_positional_order_expr_for_all_tuples {
    ($(
        $unused1:tt {
            $(($idx:tt) -> $T:ident, $U:ident, $unused3:tt,)+
        }
    )+) => {
        $(
            impl<$($T,)+> PositionalOrderExpr for ($($T,)+)
            where
                tuplities::neplety!($($T),+): NestedPositionalOrderExpr,
                Self: Expression,
            {
            }

            impl<$($T,)+> IntoPositionalOrderExpr for ($($T,)+)
            where
                tuplities::neplety!($($T),+): NestedIntoPositionalOrderExpr,
                <tuplities::neplety!($($T),+) as NestedIntoPositionalOrderExpr>::Output:
                    tuplities::FlattenNestedTuple<Flattened: PositionalOrderExpr>,
            {
                type Output = <<tuplities::neplety!($($T),+) as NestedIntoPositionalOrderExpr>::Output as tuplities::FlattenNestedTuple>::Flattened;

                fn into_positional_expr(self) -> Self::Output {
                    use tuplities::{FlattenNestedTuple, NestTuple};

                    self.nest().nested_into_positional_expr().flatten()
                }
            }
        )+
    };
}

crate::for_each_tuple!(impl_positional_order_expr_for_all_tuples);
