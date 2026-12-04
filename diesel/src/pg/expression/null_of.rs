use crate::expression::{
    AppearsOnTable, Expression, SelectableExpression, ValidGrouping, is_aggregate,
};
use crate::pg::Pg;
use crate::query_builder::{AstPass, QueryFragment, QueryId};
use crate::result::QueryResult;
use crate::sql_types::{Nullable, PgTypeName, SingleValue, SqlType, is_nullable};
use core::marker::PhantomData;

/// Creates a `NULL::type` expression, a `NULL` cast to the PostgreSQL type named by `ST`.
///
/// It gives a `NULL` the type PostgreSQL cannot infer, such as an argument of a polymorphic
/// function. `ST` needs a `name` in `#[diesel(postgres_type(..))]`.
///
/// # Example
///
/// ```rust
/// # include!("../../doctest_setup.rs");
/// #
/// # fn main() {
/// #     run_test().unwrap();
/// # }
/// #
/// # fn run_test() -> QueryResult<()> {
/// use diesel::dsl::null_of;
///
/// #     let connection = &mut establish_connection();
/// let value = diesel::select(null_of::<Integer>()).get_result::<Option<i32>>(connection)?;
/// assert_eq!(value, None);
/// #     Ok(())
/// # }
/// ```
pub fn null_of<ST>() -> null_of<ST>
where
    ST: SqlType<IsNull = is_nullable::NotNull> + SingleValue + PgTypeName,
{
    NullOf(PhantomData)
}

/// Return type of [`null_of()`](super::dsl::null_of())
#[allow(non_camel_case_types)]
pub type null_of<ST> = NullOf<ST>;

/// A `NULL::type` expression.
pub struct NullOf<ST>(PhantomData<ST>);

impl<ST> Clone for NullOf<ST> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<ST> Copy for NullOf<ST> {}

impl<ST> core::fmt::Debug for NullOf<ST> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("NullOf")
    }
}

impl<ST> Expression for NullOf<ST>
where
    ST: SqlType<IsNull = is_nullable::NotNull> + SingleValue,
{
    type SqlType = Nullable<ST>;
}

impl<ST> QueryFragment<Pg> for NullOf<ST>
where
    ST: PgTypeName,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> QueryResult<()> {
        out.push_sql("NULL::");
        ST::walk_type_name(out.reborrow())
    }
}

impl<ST: 'static> QueryId for NullOf<ST> {
    type QueryId = Self;

    const HAS_STATIC_QUERY_ID: bool = true;
}

impl<ST, QS> SelectableExpression<QS> for NullOf<ST> where Self: AppearsOnTable<QS> {}

impl<ST, QS> AppearsOnTable<QS> for NullOf<ST> where Self: Expression {}

impl<ST, GB> ValidGrouping<GB> for NullOf<ST> {
    type IsAggregate = is_aggregate::Never;
}
