//! Recursive helpers over nested tuples that the flat tuple impls delegate to.

use crate::backend::Backend;
use crate::deserialize::{
    self, CompatibleTupleElement, FromSqlRow, QueryableByName, SqlTypeLikeMarker,
    StaticallySizedRow,
};
use crate::expression::{
    AppearsOnTable, MixedAggregates, QueryMetadata, Selectable, SelectableExpression,
    TypedExpressionType, ValidGrouping,
};
use crate::insertable::{CanInsertInSingleQuery, InsertValues, Insertable};
#[cfg(any(
    feature = "__sqlite-shared",
    feature = "postgres_backend",
    feature = "mysql_backend",
    feature = "mariadb_backend"
))]
use crate::query_builder::update_statement::batch_update::{BatchKeyHelper, BatchValueHelper};
use crate::query_builder::update_statement::changeset::IntoOwned;
use crate::query_builder::update_statement::private::AllowFilterForUpdate;
use crate::query_builder::*;
use crate::query_dsl::load_dsl::CompatibleType;
use crate::query_source::*;
use crate::result::QueryResult;
use crate::row::*;
use crate::sql_types::HasSqlType;
use crate::util::TupleSize;
use alloc::vec::Vec;

macro_rules! nested_marker {
    ($(#[$meta:meta])* $name:ident<$($param:ident),*> => $bound:path) => {
        $(#[$meta])*
        #[doc(hidden)]
        pub trait $name<$($param),*> {}

        impl<H: $bound, $($param),*> $name<$($param),*> for (H,) {}

        impl<H: $bound, T: $name<$($param),*>, $($param),*> $name<$($param),*> for (H, T) {}
    };
}

nested_marker!(NestedTypedExpressionType<> => TypedExpressionType);
nested_marker!(NestedSelectableExpression<QS> => SelectableExpression<QS>);
nested_marker!(NestedAppearsOnTable<QS> => AppearsOnTable<QS>);
nested_marker!(NestedUndecoratedInsertRecord<Tab> => UndecoratedInsertRecord<Tab>);
nested_marker!(NestedAllowFilterForUpdate<P> => AllowFilterForUpdate<P>);

#[doc(hidden)]
pub trait NestedNullableTypedExpressionType {}

impl<H: SqlTypeLikeMarker + TypedExpressionType> NestedNullableTypedExpressionType for (H,) {}

impl<H, T> NestedNullableTypedExpressionType for (H, T)
where
    H: SqlTypeLikeMarker + TypedExpressionType,
    T: NestedNullableTypedExpressionType,
{
}

#[doc(hidden)]
pub trait NestedHasSqlType<N>: Backend {}

impl<DB: Backend + HasSqlType<H>, H> NestedHasSqlType<(H,)> for DB {}

impl<DB, H, T> NestedHasSqlType<(H, T)> for DB where
    DB: Backend + HasSqlType<H> + NestedHasSqlType<T>
{
}

#[doc(hidden)]
pub trait NestedQueryMetadata<N>: Backend {
    fn nested_row_metadata(
        lookup: &mut Self::MetadataLookup,
        row: &mut Vec<Option<Self::TypeMetadata>>,
    );
}

impl<DB: QueryMetadata<H>, H> NestedQueryMetadata<(H,)> for DB {
    fn nested_row_metadata(
        lookup: &mut Self::MetadataLookup,
        row: &mut Vec<Option<Self::TypeMetadata>>,
    ) {
        <DB as QueryMetadata<H>>::row_metadata(lookup, row);
    }
}

impl<DB, H, T> NestedQueryMetadata<(H, T)> for DB
where
    DB: QueryMetadata<H> + NestedQueryMetadata<T>,
{
    fn nested_row_metadata(
        lookup: &mut Self::MetadataLookup,
        row: &mut Vec<Option<Self::TypeMetadata>>,
    ) {
        <DB as QueryMetadata<H>>::row_metadata(lookup, row);
        <DB as NestedQueryMetadata<T>>::nested_row_metadata(lookup, row);
    }
}

#[doc(hidden)]
pub trait NestedSqlTypeLike {
    type SqlType;
}

impl<H: SqlTypeLikeMarker> NestedSqlTypeLike for (H,) {
    type SqlType = (H::SqlType,);
}

impl<H: SqlTypeLikeMarker, T: NestedSqlTypeLike> NestedSqlTypeLike for (H, T) {
    type SqlType = (H::SqlType, T::SqlType);
}

#[doc(hidden)]
pub trait NestedCompatibleTupleElement {
    type SqlType;
}

impl<H: CompatibleTupleElement> NestedCompatibleTupleElement for (H,) {
    type SqlType = (H::SqlType,);
}

impl<H: CompatibleTupleElement, T: NestedCompatibleTupleElement> NestedCompatibleTupleElement
    for (H, T)
{
    type SqlType = (H::SqlType, T::SqlType);
}

#[doc(hidden)]
pub trait NestedSelectable<DB: Backend> {
    type SelectExpression;

    fn nested_construct_selection() -> Self::SelectExpression;
}

impl<H: Selectable<DB>, DB: Backend> NestedSelectable<DB> for (H,) {
    type SelectExpression = (H::SelectExpression,);

    fn nested_construct_selection() -> Self::SelectExpression {
        (H::construct_selection(),)
    }
}

impl<H: Selectable<DB>, T: NestedSelectable<DB>, DB: Backend> NestedSelectable<DB> for (H, T) {
    type SelectExpression = (H::SelectExpression, T::SelectExpression);

    fn nested_construct_selection() -> Self::SelectExpression {
        (H::construct_selection(), T::nested_construct_selection())
    }
}

#[doc(hidden)]
pub trait NestedQueryId {
    type QueryId;
    const HAS_STATIC_QUERY_ID: bool;
}

impl<H: QueryId> NestedQueryId for (H,) {
    type QueryId = (H::QueryId,);
    const HAS_STATIC_QUERY_ID: bool = H::HAS_STATIC_QUERY_ID;
}

impl<H: QueryId, T: NestedQueryId> NestedQueryId for (H, T) {
    type QueryId = (H::QueryId, T::QueryId);
    const HAS_STATIC_QUERY_ID: bool = H::HAS_STATIC_QUERY_ID && T::HAS_STATIC_QUERY_ID;
}

#[doc(hidden)]
pub trait NestedValidGrouping<GB> {
    type IsAggregate;
}

impl<H: ValidGrouping<GB>, GB> NestedValidGrouping<GB> for (H,) {
    type IsAggregate = H::IsAggregate;
}

impl<H, T, GB> NestedValidGrouping<GB> for (H, T)
where
    H: ValidGrouping<GB>,
    T: NestedValidGrouping<GB>,
    H::IsAggregate: MixedAggregates<T::IsAggregate>,
{
    type IsAggregate = <H::IsAggregate as MixedAggregates<T::IsAggregate>>::Output;
}

#[doc(hidden)]
pub trait NestedTupleSize {
    const SIZE: usize;
}

impl<H: TupleSize> NestedTupleSize for (H,) {
    const SIZE: usize = H::SIZE;
}

impl<H: TupleSize, T: NestedTupleSize> NestedTupleSize for (H, T) {
    const SIZE: usize = H::SIZE + T::SIZE;
}

#[doc(hidden)]
pub trait NestedInsertable<Tab> {
    type Values;

    fn nested_values(self) -> Self::Values;
}

impl<H, ST, Tab> NestedInsertable<Tab> for (H,)
where
    H: Insertable<Tab, Values = ValuesClause<ST, Tab>>,
{
    type Values = (ST,);

    fn nested_values(self) -> Self::Values {
        (self.0.values().values,)
    }
}

impl<H, ST, T, Tab> NestedInsertable<Tab> for (H, T)
where
    H: Insertable<Tab, Values = ValuesClause<ST, Tab>>,
    T: NestedInsertable<Tab>,
{
    type Values = (ST, T::Values);

    fn nested_values(self) -> Self::Values {
        (self.0.values().values, self.1.nested_values())
    }
}

#[doc(hidden)]
pub trait NestedAsChangeset {
    type Target;
    type Changeset;

    fn nested_as_changeset(self) -> Self::Changeset;
}

impl<H: AsChangeset> NestedAsChangeset for (H,) {
    type Target = H::Target;
    type Changeset = (H::Changeset,);

    fn nested_as_changeset(self) -> Self::Changeset {
        (self.0.as_changeset(),)
    }
}

impl<H: AsChangeset, T: NestedAsChangeset<Target = H::Target>> NestedAsChangeset for (H, T) {
    type Target = H::Target;
    type Changeset = (H::Changeset, T::Changeset);

    fn nested_as_changeset(self) -> Self::Changeset {
        (self.0.as_changeset(), self.1.nested_as_changeset())
    }
}

pub(crate) trait NestedIntoOwned {
    type Owned;

    fn nested_into_owned(self) -> Self::Owned;
}

impl<H: IntoOwned> NestedIntoOwned for (H,) {
    type Owned = (H::Owned,);

    fn nested_into_owned(self) -> Self::Owned {
        (self.0.into_owned(),)
    }
}

impl<H: IntoOwned, T: NestedIntoOwned> NestedIntoOwned for (H, T) {
    type Owned = (H::Owned, T::Owned);

    fn nested_into_owned(self) -> Self::Owned {
        (self.0.into_owned(), self.1.nested_into_owned())
    }
}

#[doc(hidden)]
pub trait NestedQueryableByName<DB: Backend>: Sized {
    fn nested_build<'a>(row: &impl NamedRow<'a, DB>) -> deserialize::Result<Self>;
}

impl<H: QueryableByName<DB>, DB: Backend> NestedQueryableByName<DB> for (H,) {
    #[inline(always)]
    fn nested_build<'a>(row: &impl NamedRow<'a, DB>) -> deserialize::Result<Self> {
        Ok((H::build(row)?,))
    }
}

impl<H: QueryableByName<DB>, T: NestedQueryableByName<DB>, DB: Backend> NestedQueryableByName<DB>
    for (H, T)
{
    #[inline(always)]
    fn nested_build<'a>(row: &impl NamedRow<'a, DB>) -> deserialize::Result<Self> {
        Ok((H::build(row)?, T::nested_build(row)?))
    }
}

/// Builds a nested tuple from consecutive fields, the last element taking the rest of the row.
#[doc(hidden)]
pub trait NestedFromStaticSqlRow<ST, DB: Backend>: Sized {
    fn nested_build<'a>(full_row: &impl Row<'a, DB>, offset: usize) -> deserialize::Result<Self>;
}

impl<H, STH, DB> NestedFromStaticSqlRow<(STH,), DB> for (H,)
where
    DB: Backend,
    STH: CompatibleType<H, DB>,
    H: FromSqlRow<STH::SqlType, DB>,
{
    #[inline(always)]
    fn nested_build<'a>(full_row: &impl Row<'a, DB>, offset: usize) -> deserialize::Result<Self> {
        let row = full_row.partial_row(offset..full_row.field_count());
        Ok((H::build_from_row(&row)?,))
    }
}

impl<H, STH, T, STT, DB> NestedFromStaticSqlRow<(STH, STT), DB> for (H, T)
where
    DB: Backend,
    STH: CompatibleType<H, DB>,
    H: FromSqlRow<STH::SqlType, DB> + StaticallySizedRow<STH::SqlType, DB>,
    T: NestedFromStaticSqlRow<STT, DB>,
{
    #[inline(always)]
    fn nested_build<'a>(full_row: &impl Row<'a, DB>, offset: usize) -> deserialize::Result<Self> {
        let row = full_row.partial_row(offset..offset + H::FIELD_COUNT);
        let head = H::build_from_row(&row)?;
        Ok((head, T::nested_build(full_row, offset + H::FIELD_COUNT)?))
    }
}

/// Like `NestedFromStaticSqlRow` with plain `FromSqlRow` element types and an untyped last element.
#[doc(hidden)]
pub trait NestedFromSqlRow<ST, DB: Backend>: Sized {
    fn nested_build<'a>(full_row: &impl Row<'a, DB>, offset: usize) -> deserialize::Result<Self>;
}

impl<H, DB> NestedFromSqlRow<(crate::sql_types::Untyped,), DB> for (H,)
where
    DB: Backend,
    H: FromSqlRow<crate::sql_types::Untyped, DB>,
{
    #[inline(always)]
    fn nested_build<'a>(full_row: &impl Row<'a, DB>, offset: usize) -> deserialize::Result<Self> {
        let row = full_row.partial_row(offset..full_row.field_count());
        Ok((H::build_from_row(&row)?,))
    }
}

impl<H, STH, T, STT, DB> NestedFromSqlRow<(STH, STT), DB> for (H, T)
where
    DB: Backend,
    H: FromSqlRow<STH, DB> + StaticallySizedRow<STH, DB>,
    T: NestedFromSqlRow<STT, DB>,
{
    #[inline(always)]
    fn nested_build<'a>(full_row: &impl Row<'a, DB>, offset: usize) -> deserialize::Result<Self> {
        let row = full_row.partial_row(offset..offset + H::FIELD_COUNT);
        let head = H::build_from_row(&row)?;
        Ok((head, T::nested_build(full_row, offset + H::FIELD_COUNT)?))
    }
}

/// Walks nested element references, separating non-noop fragments with commas.
#[doc(hidden)]
pub trait NestedQueryFragment<'b, DB: Backend> {
    fn nested_walk_ast(self, out: AstPass<'_, 'b, DB>, needs_comma: bool) -> QueryResult<()>;
}

impl<'b, H: QueryFragment<DB>, DB: Backend> NestedQueryFragment<'b, DB> for (&'b H,) {
    fn nested_walk_ast(self, mut out: AstPass<'_, 'b, DB>, needs_comma: bool) -> QueryResult<()> {
        if !self.0.is_noop(out.backend())? {
            if needs_comma {
                out.push_sql(", ");
            }
            self.0.walk_ast(out.reborrow())?;
        }
        Ok(())
    }
}

impl<'b, H, T, DB> NestedQueryFragment<'b, DB> for (&'b H, T)
where
    H: QueryFragment<DB>,
    T: NestedQueryFragment<'b, DB>,
    DB: Backend,
{
    fn nested_walk_ast(
        self,
        mut out: AstPass<'_, 'b, DB>,
        mut needs_comma: bool,
    ) -> QueryResult<()> {
        if !self.0.is_noop(out.backend())? {
            if needs_comma {
                out.push_sql(", ");
            }
            self.0.walk_ast(out.reborrow())?;
            needs_comma = true;
        }
        self.1.nested_walk_ast(out, needs_comma)
    }
}

/// Column lists that all belong to one table.
#[doc(hidden)]
pub trait NestedColumnTable {
    type Table;
}

impl<H: ColumnList> NestedColumnTable for (H,) {
    type Table = H::Table;
}

impl<H: ColumnList, T: NestedColumnTable<Table = H::Table>> NestedColumnTable for (H, T) {
    type Table = H::Table;
}

/// Walks column lists through nested element references.
#[doc(hidden)]
pub trait NestedColumnListWalk<'b> {
    fn nested_walk_ast<DB: Backend>(self, out: AstPass<'_, '_, DB>, first: bool)
    -> QueryResult<()>;
}

impl<'b, H: ColumnList> NestedColumnListWalk<'b> for (&'b H,) {
    fn nested_walk_ast<DB: Backend>(
        self,
        mut out: AstPass<'_, '_, DB>,
        first: bool,
    ) -> QueryResult<()> {
        if !first {
            out.push_sql(", ");
        }
        self.0.walk_ast(out.reborrow())
    }
}

impl<'b, H: ColumnList, T: NestedColumnListWalk<'b>> NestedColumnListWalk<'b> for (&'b H, T) {
    fn nested_walk_ast<DB: Backend>(
        self,
        mut out: AstPass<'_, '_, DB>,
        first: bool,
    ) -> QueryResult<()> {
        if !first {
            out.push_sql(", ");
        }
        self.0.walk_ast(out.reborrow())?;
        self.1.nested_walk_ast(out, false)
    }
}

#[doc(hidden)]
pub trait NestedCanInsertInSingleQuery<'b, DB: Backend> {
    fn nested_check_single_rows(self);
}

impl<'b, H: CanInsertInSingleQuery<DB>, DB: Backend> NestedCanInsertInSingleQuery<'b, DB>
    for (&'b H,)
{
    fn nested_check_single_rows(self) {
        debug_assert_eq!(self.0.rows_to_insert(), Some(1));
    }
}

impl<'b, H, T, DB> NestedCanInsertInSingleQuery<'b, DB> for (&'b H, T)
where
    H: CanInsertInSingleQuery<DB>,
    T: NestedCanInsertInSingleQuery<'b, DB>,
    DB: Backend,
{
    fn nested_check_single_rows(self) {
        debug_assert_eq!(self.0.rows_to_insert(), Some(1));
        self.1.nested_check_single_rows();
    }
}

#[doc(hidden)]
pub trait NestedInsertValues<'b, DB: Backend, Tab: Table> {
    fn nested_column_names(self, out: AstPass<'_, '_, DB>, needs_comma: bool) -> QueryResult<()>;
}

impl<'b, H, DB, Tab> NestedInsertValues<'b, DB, Tab> for (&'b H,)
where
    H: InsertValues<DB, Tab>,
    DB: Backend,
    Tab: Table,
{
    fn nested_column_names(
        self,
        mut out: AstPass<'_, '_, DB>,
        needs_comma: bool,
    ) -> QueryResult<()> {
        if !self.0.is_noop(out.backend())? {
            if needs_comma {
                out.push_sql(", ");
            }
            self.0.column_names(out.reborrow())?;
        }
        Ok(())
    }
}

impl<'b, H, T, DB, Tab> NestedInsertValues<'b, DB, Tab> for (&'b H, T)
where
    H: InsertValues<DB, Tab>,
    T: NestedInsertValues<'b, DB, Tab>,
    DB: Backend,
    Tab: Table,
{
    fn nested_column_names(
        self,
        mut out: AstPass<'_, '_, DB>,
        mut needs_comma: bool,
    ) -> QueryResult<()> {
        if !self.0.is_noop(out.backend())? {
            if needs_comma {
                out.push_sql(", ");
            }
            self.0.column_names(out.reborrow())?;
            needs_comma = true;
        }
        self.1.nested_column_names(out, needs_comma)
    }
}

#[cfg(any(
    feature = "__sqlite-shared",
    feature = "postgres_backend",
    feature = "mysql_backend",
    feature = "mariadb_backend"
))]
pub(super) use self::batch::*;

#[cfg(any(
    feature = "__sqlite-shared",
    feature = "postgres_backend",
    feature = "mysql_backend",
    feature = "mariadb_backend"
))]
mod batch {
    use super::*;

    #[doc(hidden)]
    pub trait NestedBatchValueHelper<'b, DB: Backend> {
        fn nested_assign(self, out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()>;
        fn nested_column_name(self, out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()>;
        fn nested_bind_value(self, out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()>;
    }

    impl<'b, H: BatchValueHelper<DB>, DB: Backend> NestedBatchValueHelper<'b, DB> for (&'b H,) {
        fn nested_assign(self, mut out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()> {
            if !first {
                out.push_sql(", ");
            }
            self.0.assign(out)
        }
        fn nested_column_name(self, mut out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()> {
            if !first {
                out.push_sql(", ");
            }
            self.0.column_name(out)
        }
        fn nested_bind_value(self, mut out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()> {
            if !first {
                out.push_sql(", ");
            }
            self.0.bind_value(out)
        }
    }

    impl<'b, H, T, DB> NestedBatchValueHelper<'b, DB> for (&'b H, T)
    where
        H: BatchValueHelper<DB>,
        T: NestedBatchValueHelper<'b, DB>,
        DB: Backend,
    {
        fn nested_assign(self, mut out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()> {
            if !first {
                out.push_sql(", ");
            }
            self.0.assign(out.reborrow())?;
            self.1.nested_assign(out, false)
        }
        fn nested_column_name(self, mut out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()> {
            if !first {
                out.push_sql(", ");
            }
            self.0.column_name(out.reborrow())?;
            self.1.nested_column_name(out, false)
        }
        fn nested_bind_value(self, mut out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()> {
            if !first {
                out.push_sql(", ");
            }
            self.0.bind_value(out.reborrow())?;
            self.1.nested_bind_value(out, false)
        }
    }

    /// `Pks` is the nested tuple of primary key columns matching the element references.
    #[doc(hidden)]
    pub trait NestedBatchKeyHelper<'b, Pks, DB: Backend> {
        fn nested_bind_value(self, out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()>;
        fn nested_column_name(self, out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()>;
    }

    impl<'b, H, PK, DB> NestedBatchKeyHelper<'b, (PK,), DB> for (&'b H,)
    where
        H: BatchKeyHelper<PK, DB>,
        DB: Backend,
    {
        fn nested_bind_value(self, mut out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()> {
            if !first {
                out.push_sql(", ");
            }
            self.0.bind_value(out)
        }
        fn nested_column_name(self, mut out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()> {
            if !first {
                out.push_sql(", ");
            }
            self.0.column_name(out)
        }
    }

    impl<'b, H, PK, T, PkTail, DB> NestedBatchKeyHelper<'b, (PK, PkTail), DB> for (&'b H, T)
    where
        H: BatchKeyHelper<PK, DB>,
        T: NestedBatchKeyHelper<'b, PkTail, DB>,
        DB: Backend,
    {
        fn nested_bind_value(self, mut out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()> {
            if !first {
                out.push_sql(", ");
            }
            self.0.bind_value(out.reborrow())?;
            self.1.nested_bind_value(out, false)
        }
        fn nested_column_name(self, mut out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()> {
            if !first {
                out.push_sql(", ");
            }
            self.0.column_name(out.reborrow())?;
            self.1.nested_column_name(out, false)
        }
    }

    /// Implemented on the nested element types, `PkRefs` being nested primary key references.
    #[doc(hidden)]
    pub trait NestedBatchKeyAssign<'b, PkRefs, DB: Backend> {
        fn nested_assign(pks: PkRefs, out: AstPass<'_, 'b, DB>, first: bool) -> QueryResult<()>;
    }

    impl<'b, H, PK, DB> NestedBatchKeyAssign<'b, (&'b PK,), DB> for (H,)
    where
        H: BatchKeyHelper<PK, DB>,
        DB: Backend,
    {
        fn nested_assign(
            pks: (&'b PK,),
            mut out: AstPass<'_, 'b, DB>,
            first: bool,
        ) -> QueryResult<()> {
            if !first {
                out.push_sql(" AND ");
            }
            H::assign(pks.0, out)
        }
    }

    impl<'b, H, PK, T, PkTail, DB> NestedBatchKeyAssign<'b, (&'b PK, PkTail), DB> for (H, T)
    where
        H: BatchKeyHelper<PK, DB>,
        T: NestedBatchKeyAssign<'b, PkTail, DB>,
        DB: Backend,
    {
        fn nested_assign(
            pks: (&'b PK, PkTail),
            mut out: AstPass<'_, 'b, DB>,
            first: bool,
        ) -> QueryResult<()> {
            if !first {
                out.push_sql(" AND ");
            }
            H::assign(pks.0, out.reborrow())?;
            T::nested_assign(pks.1, out, false)
        }
    }
}
