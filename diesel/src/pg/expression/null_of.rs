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
/// It passes a type to a function that reads only the type of an argument, such as the `base`
/// argument of [`jsonb_populate_recordset`](crate::pg::table_functions::jsonb_populate_recordset()).
/// `ST` needs a `name` in `#[diesel(postgres_type(..))]`.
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
/// #     use diesel::connection::SimpleConnection;
/// use diesel::dsl::{null_of, sql};
/// use diesel::pg::table_functions::jsonb_populate_recordset;
///
/// #[derive(Clone, diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
/// #[diesel(postgres_type(name = "person"))]
/// struct Person;
///
/// diesel::view! {
///     people {
///         name -> Nullable<Text>,
///     }
/// }
///
/// #     let connection = &mut establish_connection();
/// #     connection.batch_execute("CREATE TYPE pg_temp.person AS (name text, age int4)")?;
/// let names = jsonb_populate_recordset::<people::view, _, _, _, _>(
///     null_of::<Person>(),
///     sql::<Jsonb>(r#"'[{"name": "Sean", "age": 40}]'::jsonb"#),
/// )
/// .select(people::name)
/// .load::<Option<String>>(connection)?;
/// assert_eq!(names, [Some("Sean".to_owned())]);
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
