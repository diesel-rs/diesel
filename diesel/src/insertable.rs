use crate::backend::{Backend, DieselReserveSpecialization, SqlDialect, sql_dialect};
use crate::expression::grouped::Grouped;
use crate::expression::{AppearsOnTable, Expression};
use crate::query_builder::insert_statement::{DefaultValues, InsertFromSelect};
use crate::query_builder::{
    AstPass, BatchInsert, InsertStatement, NoFromClause, QueryFragment, QueryId, SingleQueryBatch,
    UndecoratedInsertRecord, ValuesClause,
};
use crate::query_source::{Column, Table};
use crate::result::QueryResult;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::marker::PhantomData;

/// Represents that a structure can be used to insert a new row into the
/// database. This is automatically implemented for `&[T]` and `&Vec<T>` for
/// inserting more than one record.
///
/// This trait can be [derived](derive@Insertable)
pub trait Insertable<T> {
    /// The `VALUES` clause to insert these records
    ///
    /// The types used here are generally internal to Diesel.
    /// Implementations of this trait should use the `Values`
    /// type of other `Insertable` types.
    /// For example `<diesel::dsl::Eq<column, &str> as Insertable<table>>::Values`.
    type Values;

    /// Construct `Self::Values`
    ///
    /// Implementations of this trait typically call `.values`
    /// on other `Insertable` types.
    fn values(self) -> Self::Values;

    /// Insert `self` into a given table.
    ///
    /// `foo.insert_into(table)` is identical to `insert_into(table).values(foo)`.
    /// However, when inserting from a select statement,
    /// this form is generally preferred.
    ///
    /// # Example
    ///
    /// ```rust
    /// # include!("doctest_setup.rs");
    /// #
    /// # // Reading the query result requires reading memory allocated by the
    /// # // native sqlite library, which miri cannot track provenance for.
    /// # #[cfg(miri)]
    /// # fn main() {}
    /// # #[cfg(not(miri))]
    /// # fn main() {
    /// #     run_test().unwrap();
    /// # }
    /// #
    /// # fn run_test() -> QueryResult<()> {
    /// #     use schema::{posts, users};
    /// #     let conn = &mut establish_connection();
    /// #     diesel::delete(posts::table).execute(conn)?;
    /// users::table
    ///     .select((users::name.concat("'s First Post"), users::id))
    ///     .insert_into(posts::table)
    ///     .into_columns((posts::title, posts::user_id))
    ///     .execute(conn)?;
    ///
    /// let inserted_posts = posts::table.select(posts::title).load::<String>(conn)?;
    /// let expected = vec!["Sean's First Post", "Tess's First Post"];
    /// assert_eq!(expected, inserted_posts);
    /// #     Ok(())
    /// # }
    /// ```
    fn insert_into(self, table: T) -> InsertStatement<T, Self::Values>
    where
        T: Table,
        Self: Sized,
    {
        crate::insert_into(table).values(self)
    }
}

#[doc(inline)]
pub use diesel_derives::Insertable;

pub trait CanInsertInSingleQuery<DB: Backend> {
    /// How many rows will this query insert?
    ///
    /// This function should only return `None` when the query is valid on all
    /// backends, regardless of how many rows get inserted.
    fn rows_to_insert(&self) -> Option<usize>;
}

impl<T, DB> CanInsertInSingleQuery<DB> for &T
where
    T: ?Sized + CanInsertInSingleQuery<DB>,
    DB: Backend,
{
    fn rows_to_insert(&self) -> Option<usize> {
        (*self).rows_to_insert()
    }
}

impl<T, U, DB> CanInsertInSingleQuery<DB> for ColumnInsertValue<T, U>
where
    DB: Backend,
{
    fn rows_to_insert(&self) -> Option<usize> {
        Some(1)
    }
}

impl<V, DB> CanInsertInSingleQuery<DB> for DefaultableColumnInsertValue<V>
where
    DB: Backend,
    V: CanInsertInSingleQuery<DB>,
{
    fn rows_to_insert(&self) -> Option<usize> {
        Some(1)
    }
}

/// Marker: the values contain a defaultable (default-valued) column.
///
/// Moved here from `insert_with_default_for_sqlite` so backend-generic
/// construction (`Insertable::values`) can decide, at the type level,
/// whether a batch goes through the single-statement path
/// (`SingleQueryBatch`) or stays a plain `BatchInsert` (split per-row
/// via the SQLite dispatch). The `Out` projection is the decision:
/// `No` wraps, `Yes` does not.
#[allow(missing_debug_implementations, missing_copy_implementations)]
pub struct Yes;

impl Default for Yes {
    fn default() -> Self {
        Yes
    }
}

/// Marker: the values contain no defaultable column.
#[allow(missing_debug_implementations, missing_copy_implementations)]
pub struct No;

impl Default for No {
    fn default() -> Self {
        No
    }
}

// These markers and traits are `pub` because they appear in bounds of the
// `pub` `Insertable` impls below; `pub(crate)` would trip `private_bounds`.
// They are not intended for downstream use.
pub trait Any<Rhs> {
    /// The combined marker: `No` only when both sides are `No`.
    type Out: Any<Yes> + Any<No>;
}

impl Any<No> for No {
    type Out = No;
}

impl Any<Yes> for No {
    type Out = Yes;
}

impl Any<No> for Yes {
    type Out = Yes;
}

impl Any<Yes> for Yes {
    type Out = Yes;
}

/// Whether a set of insert values contains a defaultable (default-valued)
/// column, as the `Out` marker: `No` when it does not, `Yes` when it does.
pub trait ContainsDefaultableValue {
    type Out: Any<Yes> + Any<No>;
}

impl<C, B> ContainsDefaultableValue for ColumnInsertValue<C, B> {
    type Out = No;
}

impl<I> ContainsDefaultableValue for DefaultableColumnInsertValue<I> {
    type Out = Yes;
}

impl<I, const SIZE: usize> ContainsDefaultableValue for [I; SIZE]
where
    I: ContainsDefaultableValue,
{
    type Out = I::Out;
}

impl<I, T> ContainsDefaultableValue for ValuesClause<I, T>
where
    I: ContainsDefaultableValue,
{
    type Out = I::Out;
}

impl<T> ContainsDefaultableValue for &T
where
    T: ContainsDefaultableValue,
{
    type Out = T::Out;
}

// A SELECT supplies every column; nothing in it is defaultable.
impl<S, C> ContainsDefaultableValue for InsertFromSelect<S, C> {
    type Out = No;
}

// `DEFAULT VALUES` is all-defaults, so it stays a plain `BatchInsert`
// (the `Yes` path) — exactly the container it had before this change.
impl ContainsDefaultableValue for DefaultValues {
    type Out = Yes;
}

macro_rules! tuple_impls {
        ($(
            $Tuple:tt {
                $(($idx:tt) -> $T:ident, $ST:ident, $TT:ident,)+
            }
        )+) => {
            $(
                impl_contains_defaultable_value!($($T,)*);
            )*
        }
    }

macro_rules! impl_contains_defaultable_value {
      (
        @build
        start_ts = [$($ST: ident,)*],
        ts = [$T1: ident,],
        bounds = [$($bounds: tt)*],
        out = [$($out: tt)*],
    )=> {
        impl<$($ST,)*> ContainsDefaultableValue for ($($ST,)*)
        where
            $($ST: ContainsDefaultableValue,)*
            $($bounds)*
            $T1::Out: Any<$($out)*>,
        {
            type Out = <$T1::Out as Any<$($out)*>>::Out;
        }

    };
    (
        @build
        start_ts = [$($ST: ident,)*],
        ts = [$T1: ident, $($T: ident,)+],
        bounds = [$($bounds: tt)*],
        out = [$($out: tt)*],
    )=> {
        impl_contains_defaultable_value! {
            @build
            start_ts = [$($ST,)*],
            ts = [$($T,)*],
            bounds = [$($bounds)* $T1::Out: Any<$($out)*>,],
            out = [<$T1::Out as Any<$($out)*>>::Out],
        }
    };
    ($T1: ident, $($T: ident,)+) => {
        impl_contains_defaultable_value! {
            @build
            start_ts = [$T1, $($T,)*],
            ts = [$($T,)*],
            bounds = [],
            out = [$T1::Out],
        }
    };
    ($T1: ident,) => {
        impl<$T1> ContainsDefaultableValue for ($T1,)
        where $T1: ContainsDefaultableValue,
        {
            type Out = <$T1 as ContainsDefaultableValue>::Out;
        }
    }
}

crate::for_each_tuple!(tuple_impls);

/// Selects the batch-insert container for a set of values based on
/// whether they contain a defaultable (default-valued) column.
///
/// Implemented for the `No`/`Yes` markers — distinct concrete types,
/// so the two impls never overlap: `No` values are wrapped in
/// `SingleQueryBatch` (single-statement path on SQLite); `Yes`
/// values stay a plain `BatchInsert` (split per-row via the SQLite
/// dispatch). The decision is the `ContainsDefaultableValue::Out`
/// projection of the element type, taken at construction.
pub trait WrapBatchInsert<Tab, V, QId, const STABLE_QUERY_ID: bool> {
    /// The batch container: `SingleQueryBatch` for `No`, plain
    /// `BatchInsert` for `Yes`.
    type Output;
    /// Wraps the values in the container selected by the marker.
    fn wrap(values: V) -> Self::Output;
}

impl<Tab, V, QId, const STABLE_QUERY_ID: bool> WrapBatchInsert<Tab, V, QId, STABLE_QUERY_ID>
    for No
{
    type Output = SingleQueryBatch<V, Tab, QId, STABLE_QUERY_ID>;
    fn wrap(values: V) -> Self::Output {
        SingleQueryBatch::new(BatchInsert::new(values))
    }
}

impl<Tab, V, QId, const STABLE_QUERY_ID: bool> WrapBatchInsert<Tab, V, QId, STABLE_QUERY_ID>
    for Yes
{
    type Output = BatchInsert<V, Tab, QId, STABLE_QUERY_ID>;
    fn wrap(values: V) -> Self::Output {
        BatchInsert::new(values)
    }
}

/// For one row's values type `Self`, the batch container holding
/// `Vec<Self>`: `SingleQueryBatch` when `Self` contains no
/// defaultable value, plain `BatchInsert` when it does. A single
/// impl, generic over the marker `O` — the compiler infers `O` from
/// `Self: ContainsDefaultableValue<Out = O>` at each use site (the
/// same inference the SQLite `ExecuteDsl` dispatch uses), and the
/// `No`/`Yes` branch lives in `WrapBatchInsert`, implemented only
/// for the concrete markers. An abstract `Out` projection alone
/// cannot select an impl, which is why the marker must travel as
/// the inferred generic `O` rather than as a projection.
pub trait BatchValues<Tab, QId, const STABLE_QUERY_ID: bool> {
    /// The batch container for `Vec<Self>`.
    type Output;
    /// Wraps the collected values in the container selected by the marker.
    fn wrap(values: Vec<Self>) -> Self::Output
    where
        Self: Sized;
}

impl<T, Tab, QId, const STABLE_QUERY_ID: bool, O> BatchValues<Tab, QId, STABLE_QUERY_ID> for T
where
    T: ContainsDefaultableValue<Out = O>,
    O: WrapBatchInsert<Tab, Vec<T>, QId, STABLE_QUERY_ID>,
{
    type Output = <O as WrapBatchInsert<Tab, Vec<T>, QId, STABLE_QUERY_ID>>::Output;
    fn wrap(values: Vec<Self>) -> Self::Output {
        <O as WrapBatchInsert<Tab, Vec<T>, QId, STABLE_QUERY_ID>>::wrap(values)
    }
}

pub trait InsertValues<DB: Backend, T: Table>: QueryFragment<DB> {
    fn column_names(&self, out: AstPass<'_, '_, DB>) -> QueryResult<()>;
}

#[derive(Debug, Copy, Clone, QueryId)]
#[doc(hidden)]
pub struct ColumnInsertValue<Col, Expr> {
    pub(crate) expr: Expr,
    p: PhantomData<Col>,
}

impl<Col, Expr> ColumnInsertValue<Col, Expr> {
    pub(crate) fn new(expr: Expr) -> Self {
        Self {
            expr,
            p: PhantomData,
        }
    }
}

#[derive(Debug, Default, Copy, Clone)]
#[doc(hidden)]
pub enum DefaultableColumnInsertValue<T> {
    Expression(T),
    #[default]
    Default,
}

impl<T> QueryId for DefaultableColumnInsertValue<T> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<Col, Expr, DB> InsertValues<DB, Col::Table>
    for DefaultableColumnInsertValue<ColumnInsertValue<Col, Expr>>
where
    DB: Backend + SqlDialect<InsertWithDefaultKeyword = sql_dialect::default_keyword_for_insert::IsoSqlDefaultKeyword>,
    Col: Column,
    Expr: Expression<SqlType = Col::SqlType> + AppearsOnTable<NoFromClause>,
    Self: QueryFragment<DB>,
{
    fn column_names(&self, mut out: AstPass<'_, '_, DB>) -> QueryResult<()> {
        out.push_identifier(Col::NAME)?;
        Ok(())
    }
}

impl<Col, Expr, DB> InsertValues<DB, Col::Table> for ColumnInsertValue<Col, Expr>
where
    DB: Backend,
    Col: Column,
    Expr: Expression<SqlType = Col::SqlType> + AppearsOnTable<NoFromClause>,
    Self: QueryFragment<DB>,
{
    fn column_names(&self, mut out: AstPass<'_, '_, DB>) -> QueryResult<()> {
        out.push_identifier(Col::NAME)?;
        Ok(())
    }
}

impl<Expr, DB> QueryFragment<DB> for DefaultableColumnInsertValue<Expr>
where
    DB: Backend,
    Self: QueryFragment<DB, DB::InsertWithDefaultKeyword>,
{
    fn walk_ast<'b>(&'b self, pass: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        <Self as QueryFragment<DB, DB::InsertWithDefaultKeyword>>::walk_ast(self, pass)
    }
}

impl<Expr, DB> QueryFragment<DB, sql_dialect::default_keyword_for_insert::IsoSqlDefaultKeyword> for DefaultableColumnInsertValue<Expr>
where
    DB: Backend + SqlDialect<InsertWithDefaultKeyword = sql_dialect::default_keyword_for_insert::IsoSqlDefaultKeyword>,
    Expr: QueryFragment<DB>,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        out.unsafe_to_cache_prepared();
        if let Self::Expression(ref inner) = *self {
            inner.walk_ast(out.reborrow())?;
        } else {
            out.push_sql("DEFAULT");
        }
        Ok(())
    }
}

impl<Col, Expr, DB> QueryFragment<DB> for ColumnInsertValue<Col, Expr>
where
    DB: Backend + DieselReserveSpecialization,
    Expr: QueryFragment<DB>,
{
    fn walk_ast<'b>(&'b self, pass: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        self.expr.walk_ast(pass)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl<Col, Expr> InsertValues<crate::sqlite::Sqlite, Col::Table>
    for DefaultableColumnInsertValue<ColumnInsertValue<Col, Expr>>
where
    Col: Column,
    Expr: Expression<SqlType = Col::SqlType> + AppearsOnTable<NoFromClause>,
    Self: QueryFragment<crate::sqlite::Sqlite>,
{
    fn column_names(&self, mut out: AstPass<'_, '_, crate::sqlite::Sqlite>) -> QueryResult<()> {
        if let Self::Expression(..) = *self {
            out.push_identifier(Col::NAME)?;
        }
        Ok(())
    }
}

#[cfg(feature = "__sqlite-shared")]
impl<Col, Expr>
    QueryFragment<
        crate::sqlite::Sqlite,
        crate::backend::sql_dialect::default_keyword_for_insert::DoesNotSupportDefaultKeyword,
    > for DefaultableColumnInsertValue<ColumnInsertValue<Col, Expr>>
where
    Expr: QueryFragment<crate::sqlite::Sqlite>,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, crate::sqlite::Sqlite>) -> QueryResult<()> {
        if let Self::Expression(ref inner) = *self {
            inner.walk_ast(out.reborrow())?;
        }
        Ok(())
    }
}

// The `Out: WrapBatchInsert` bound is load-bearing: see `BatchValues`.
// It must be repeated verbatim at all seven sites.
impl<'a, T, Tab> Insertable<Tab> for &'a [T]
where
    &'a T: UndecoratedInsertRecord<Tab> + Insertable<Tab>,
    <&'a T as Insertable<Tab>>::Values: ContainsDefaultableValue,
    <<&'a T as Insertable<Tab>>::Values as ContainsDefaultableValue>::Out:
        WrapBatchInsert<Tab, Vec<<&'a T as Insertable<Tab>>::Values>, (), false>,
{
    type Values = <<&'a T as Insertable<Tab>>::Values as BatchValues<Tab, (), false>>::Output;

    fn values(self) -> Self::Values {
        let values = self.iter().map(Insertable::values).collect::<Vec<_>>();
        <<&'a T as Insertable<Tab>>::Values as BatchValues<Tab, (), false>>::wrap(values)
    }
}

impl<'a, T, Tab> Insertable<Tab> for &'a Vec<T>
where
    &'a [T]: Insertable<Tab>,
{
    type Values = <&'a [T] as Insertable<Tab>>::Values;

    fn values(self) -> Self::Values {
        (&**self).values()
    }
}

impl<T, Tab> Insertable<Tab> for Vec<T>
where
    T: Insertable<Tab> + UndecoratedInsertRecord<Tab>,
    T::Values: ContainsDefaultableValue,
    <T::Values as ContainsDefaultableValue>::Out: WrapBatchInsert<Tab, Vec<T::Values>, (), false>,
{
    type Values = <T::Values as BatchValues<Tab, (), false>>::Output;

    fn values(self) -> Self::Values {
        let values = self.into_iter().map(Insertable::values).collect::<Vec<_>>();
        <T::Values as BatchValues<Tab, (), false>>::wrap(values)
    }
}

impl<T, Tab, const N: usize> Insertable<Tab> for [T; N]
where
    T: Insertable<Tab>,
    T::Values: ContainsDefaultableValue,
    <T::Values as ContainsDefaultableValue>::Out:
        WrapBatchInsert<Tab, Vec<T::Values>, [T::Values; N], true>,
{
    type Values = <T::Values as BatchValues<Tab, [T::Values; N], true>>::Output;

    fn values(self) -> Self::Values {
        let values = self.into_iter().map(Insertable::values).collect::<Vec<_>>();
        <T::Values as BatchValues<Tab, [T::Values; N], true>>::wrap(values)
    }
}

impl<'a, T, Tab, const N: usize> Insertable<Tab> for &'a [T; N]
where
    T: Insertable<Tab>,
    &'a T: Insertable<Tab>,
    <&'a T as Insertable<Tab>>::Values: ContainsDefaultableValue,
    <<&'a T as Insertable<Tab>>::Values as ContainsDefaultableValue>::Out:
        WrapBatchInsert<Tab, Vec<<&'a T as Insertable<Tab>>::Values>, [T::Values; N], true>,
{
    // We can reuse the query id for [T; N] here as this
    // compiles down to the same query
    type Values =
        <<&'a T as Insertable<Tab>>::Values as BatchValues<Tab, [T::Values; N], true>>::Output;

    fn values(self) -> Self::Values {
        let values = self.iter().map(Insertable::values).collect();
        <<&'a T as Insertable<Tab>>::Values as BatchValues<Tab, [T::Values; N], true>>::wrap(values)
    }
}

impl<T, Tab, const N: usize> Insertable<Tab> for Box<[T; N]>
where
    T: Insertable<Tab>,
    T::Values: ContainsDefaultableValue,
    <T::Values as ContainsDefaultableValue>::Out:
        WrapBatchInsert<Tab, Vec<T::Values>, [T::Values; N], true>,
{
    // We can reuse the query id for [T; N] here as this
    // compiles down to the same query
    type Values = <T::Values as BatchValues<Tab, [T::Values; N], true>>::Output;

    fn values(self) -> Self::Values {
        let v = Vec::from(self as Box<[T]>);
        let values = v.into_iter().map(Insertable::values).collect::<Vec<_>>();
        <T::Values as BatchValues<Tab, [T::Values; N], true>>::wrap(values)
    }
}

/// Shared `Insertable::values` body for the `Rc<[T; N]>` and
/// `Arc<[T; N]>` impls below: both hold the array behind shared
/// ownership, so the elements cannot be moved out and are cloned
/// before being wrapped as a batch.
fn batch_values_from_shared_array<T, Tab, const N: usize>(
    values: &[T],
) -> <T::Values as BatchValues<Tab, [T::Values; N], true>>::Output
where
    T: Insertable<Tab> + Clone,
    T::Values: ContainsDefaultableValue,
    <T::Values as ContainsDefaultableValue>::Out:
        WrapBatchInsert<Tab, Vec<T::Values>, [T::Values; N], true>,
{
    let values = values
        .iter()
        .map(|value| Insertable::values(value.clone()))
        .collect::<Vec<_>>();
    <T::Values as BatchValues<Tab, [T::Values; N], true>>::wrap(values)
}

impl<T, Tab, const N: usize> Insertable<Tab> for alloc::rc::Rc<[T; N]>
where
    T: Insertable<Tab> + core::clone::Clone,
    T::Values: ContainsDefaultableValue,
    <T::Values as ContainsDefaultableValue>::Out:
        WrapBatchInsert<Tab, Vec<T::Values>, [T::Values; N], true>,
{
    // We can reuse the query id for [T; N] here as this compiles down to the
    // same query. `T: Clone` is required because shared ownership of `Rc`
    // prevents moving the array elements out; we clone via `<[T]>::to_vec()`.
    // The `Box<[T; N]>` impl above does not need this bound because it owns
    // the array exclusively and can move elements out via `Vec::from`.
    type Values = <T::Values as BatchValues<Tab, [T::Values; N], true>>::Output;

    fn values(self) -> Self::Values {
        batch_values_from_shared_array(&self[..])
    }
}

impl<T, Tab, const N: usize> Insertable<Tab> for alloc::sync::Arc<[T; N]>
where
    T: Insertable<Tab> + core::clone::Clone,
    T::Values: ContainsDefaultableValue,
    <T::Values as ContainsDefaultableValue>::Out:
        WrapBatchInsert<Tab, Vec<T::Values>, [T::Values; N], true>,
{
    // See the `Rc<[T; N]>` impl above for the `T: Clone` rationale.
    type Values = <T::Values as BatchValues<Tab, [T::Values; N], true>>::Output;

    fn values(self) -> Self::Values {
        batch_values_from_shared_array(&self[..])
    }
}

mod private {
    // This helper exists to differentiate between
    // Insertable implementations for tuples and for single values
    #[allow(missing_debug_implementations)]
    pub struct InsertableOptionHelper<T, V>(
        pub(crate) Option<T>,
        pub(crate) core::marker::PhantomData<V>,
    );
}

pub(crate) use self::private::InsertableOptionHelper;

impl<T, Tab, V> Insertable<Tab> for Option<T>
where
    T: Insertable<Tab, Values = ValuesClause<V, Tab>>,
    InsertableOptionHelper<T, V>: Insertable<Tab>,
{
    type Values = <InsertableOptionHelper<T, V> as Insertable<Tab>>::Values;

    fn values(self) -> Self::Values {
        InsertableOptionHelper(self, PhantomData).values()
    }
}

impl<T, Tab, Expr, Col> Insertable<Tab> for InsertableOptionHelper<T, ColumnInsertValue<Col, Expr>>
where
    T: Insertable<Tab, Values = ValuesClause<ColumnInsertValue<Col, Expr>, Tab>>,
{
    type Values = ValuesClause<DefaultableColumnInsertValue<ColumnInsertValue<Col, Expr>>, Tab>;

    fn values(self) -> Self::Values {
        ValuesClause::new(
            self.0
                .map(|v| DefaultableColumnInsertValue::Expression(Insertable::values(v).values))
                .unwrap_or_default(),
        )
    }
}

impl<'a, T, Tab> Insertable<Tab> for &'a Option<T>
where
    Option<&'a T>: Insertable<Tab>,
{
    type Values = <Option<&'a T> as Insertable<Tab>>::Values;

    fn values(self) -> Self::Values {
        self.as_ref().values()
    }
}

impl<L, R, Tab> Insertable<Tab> for Grouped<crate::expression::operators::Eq<L, R>>
where
    crate::expression::operators::Eq<L, R>: Insertable<Tab>,
{
    type Values = <crate::expression::operators::Eq<L, R> as Insertable<Tab>>::Values;

    fn values(self) -> Self::Values {
        self.0.values()
    }
}

impl<'a, L, R, Tab> Insertable<Tab> for &'a Grouped<crate::expression::operators::Eq<L, R>>
where
    &'a crate::expression::operators::Eq<L, R>: Insertable<Tab>,
{
    type Values = <&'a crate::expression::operators::Eq<L, R> as Insertable<Tab>>::Values;

    fn values(self) -> Self::Values {
        self.0.values()
    }
}
