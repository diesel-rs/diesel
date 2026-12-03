use crate::associations::BelongsTo;
use crate::backend::Backend;
use crate::deserialize::{self, FromSqlRow, FromStaticSqlRow, Queryable, SqlTypeLikeMarker};
use crate::expression::{
    AppearsOnTable, Expression, IsContainedInGroupBy, QueryMetadata, Selectable,
    SelectableExpression, TypedExpressionType, ValidGrouping, is_contained_in_group_by,
};
use crate::insertable::{CanInsertInSingleQuery, InsertValues, Insertable, InsertableOptionHelper};
#[cfg(any(
    feature = "__sqlite-shared",
    feature = "postgres_backend",
    feature = "mysql_backend",
    feature = "mariadb_backend"
))]
use crate::query_builder::update_statement::batch_update::{BatchKeyHelper, BatchValueHelper};
use crate::query_builder::*;
use crate::query_dsl::load_dsl::CompatibleType;
use crate::query_source::*;
use crate::result::QueryResult;
use crate::row::*;
use crate::sql_types::{HasSqlType, IntoNullable, Nullable, OneIsNullable, SqlType};
use crate::util::{TupleAppend, TupleSize};
use alloc::vec::Vec;
use tuplities::{FlattenNestedTuple, NestTuple, NestTupleRef};

mod nested;
use self::nested::*;

impl<T> TupleSize for T
where
    T: crate::sql_types::SingleValue,
{
    const SIZE: usize = 1;
}

/// Recursive `SqlType` over nested tuples.
#[doc(hidden)]
pub trait NestedSqlType {
    type IsNull: OneIsNullable<crate::sql_types::is_nullable::IsNullable>
        + OneIsNullable<crate::sql_types::is_nullable::NotNull>;
}

impl<H: SqlType> NestedSqlType for (H,) {
    type IsNull = H::IsNull;
}

impl<H: SqlType, T: NestedSqlType> NestedSqlType for (H, T)
where
    H::IsNull: OneIsNullable<T::IsNull>,
{
    type IsNull = <H::IsNull as OneIsNullable<T::IsNull>>::Out;
}

/// Recursive `IsContainedInGroupBy` over nested tuples.
#[doc(hidden)]
pub trait NestedIsContainedInGroupBy<Col> {
    type Output;
}

impl<H: IsContainedInGroupBy<Col>, Col> NestedIsContainedInGroupBy<Col> for (H,) {
    type Output = H::Output;
}

impl<H, T, Col> NestedIsContainedInGroupBy<Col> for (H, T)
where
    H: IsContainedInGroupBy<Col>,
    T: NestedIsContainedInGroupBy<Col>,
    H::Output: is_contained_in_group_by::IsAny<T::Output>,
{
    type Output = <H::Output as is_contained_in_group_by::IsAny<T::Output>>::Output;
}

macro_rules! fake_variadic {
    (1i32 -> $($tt: tt)*) => {
        #[cfg_attr(diesel_docsrs, doc(fake_variadic))]
        $($tt)*
    };
    ($idx:tt -> $($tt: tt)*) => {
        #[cfg_attr(diesel_docsrs, doc(hidden))]
        $($tt)*
    };
}

macro_rules! tuple_impls {
    ($(
        $Tuple:tt {
            $(($idx:tt) -> $T:ident, $ST:ident, $TT:ident,)+
        }
    )+) => {
        $(
            impl<$($T,)+ Col> IsContainedInGroupBy<Col> for ($($T,)+)
            where
                Col: QueryRelationField,
                tuplities::neplety!($($T),+): NestedIsContainedInGroupBy<Col>,
            {
                type Output = <tuplities::neplety!($($T),+) as NestedIsContainedInGroupBy<Col>>::Output;
            }

            fake_variadic!{
                $Tuple ->
                impl<$($T),+, __DB> HasSqlType<($($T,)+)> for __DB where
                    __DB: nested::NestedHasSqlType<tuplities::neplety!($($T),+)>,
                {
                    fn metadata(_: &mut __DB::MetadataLookup) -> __DB::TypeMetadata {
                        unreachable!("Tuples should never implement `ToSql` directly");
                    }
                }
            }

            impl_from_sql_row!(($($T,)+), ($($ST,)+));

            fake_variadic! {
                $Tuple ->
                #[diagnostic::do_not_recommend]
                impl<$($T: Expression),+> Expression for ($($T,)+)
                where ($($T::SqlType, )*): TypedExpressionType
                {
                    type SqlType = ($(<$T as Expression>::SqlType,)+);
                }
            }
            fake_variadic! {
                $Tuple ->
                impl<$($T,)*> TypedExpressionType for ($($T,)*)
                where tuplities::neplety!($($T),+): nested::NestedTypedExpressionType {}
            }
            fake_variadic! {
                $Tuple ->
                impl<$($T,)*> TypedExpressionType for Nullable<($($T,)*)>
                where
                    tuplities::neplety!($($T),+): nested::NestedNullableTypedExpressionType,
                    ($($T,)*): SqlTypeLikeMarker,
                {
                }
            }
            fake_variadic! {
                $Tuple ->
                impl<$($T,)*> IntoNullable for ($($T,)*)
                where Self: SqlTypeLikeMarker,
                {
                    type Nullable = Nullable<($($T,)*)>;
                }
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T,)+ __DB> Selectable<__DB> for ($($T,)+)
                where
                    __DB: Backend,
                    tuplities::neplety!($($T),+): nested::NestedSelectable<__DB>,
                    <tuplities::neplety!($($T),+) as nested::NestedSelectable<__DB>>::SelectExpression:
                        FlattenNestedTuple<Flattened: Expression>,
                {
                    type SelectExpression = <<tuplities::neplety!($($T),+) as nested::NestedSelectable<__DB>>::SelectExpression as FlattenNestedTuple>::Flattened;

                    fn construct_selection() -> Self::SelectExpression {
                        <tuplities::neplety!($($T),+) as nested::NestedSelectable<__DB>>::nested_construct_selection().flatten()
                    }
                }
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T,)+ __DB: Backend> QueryFragment<__DB> for ($($T,)+)
                where for<'b> tuplities::neplety!($(&'b $T),+): nested::NestedQueryFragment<'b, __DB>,
                {
                    fn walk_ast<'b>(&'b self, out: AstPass<'_, 'b, __DB>) -> QueryResult<()> {
                        self.nest_ref().nested_walk_ast(out, false)
                    }
                }
            }

            // cannot use `#[diagnostic::do_not_recommend]` here yet to hide tuple impls
            // as this makes the error message worse (not saying which column is problematic)
            impl<$($T,)+> ColumnList for ($($T,)+)
            where
                tuplities::neplety!($($T),+): nested::NestedColumnTable,
                for<'b> tuplities::neplety!($(&'b $T),+): nested::NestedColumnListWalk<'b>,
            {
                type Table = <tuplities::neplety!($($T),+) as nested::NestedColumnTable>::Table;

                fn walk_ast<__DB: Backend>(&self, out: AstPass<'_, '_, __DB>) -> QueryResult<()> {
                    self.nest_ref().nested_walk_ast(out, true)
                }
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T),+> QueryId for ($($T,)+)
                where
                    tuplities::neplety!($($T),+): nested::NestedQueryId,
                    <tuplities::neplety!($($T),+) as nested::NestedQueryId>::QueryId:
                        FlattenNestedTuple<Flattened: core::any::Any>,
                {
                    type QueryId = <<tuplities::neplety!($($T),+) as nested::NestedQueryId>::QueryId as FlattenNestedTuple>::Flattened;

                    const HAS_STATIC_QUERY_ID: bool = <tuplities::neplety!($($T),+) as nested::NestedQueryId>::HAS_STATIC_QUERY_ID;
                }
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T,)+ __GroupByClause> ValidGrouping<__GroupByClause> for ($($T,)+)
                where tuplities::neplety!($($T),+): nested::NestedValidGrouping<__GroupByClause>,
                {
                    type IsAggregate = <tuplities::neplety!($($T),+) as nested::NestedValidGrouping<__GroupByClause>>::IsAggregate;
                }
            }

            impl<$($T,)+ Tab> UndecoratedInsertRecord<Tab> for ($($T,)+)
            where tuplities::neplety!($($T),+): nested::NestedUndecoratedInsertRecord<Tab>,
            {
            }

            impl<$($T,)+ __DB> CanInsertInSingleQuery<__DB> for ($($T,)+)
            where
                __DB: Backend,
                for<'b> tuplities::neplety!($(&'b $T),+): nested::NestedCanInsertInSingleQuery<'b, __DB>,
            {
                fn rows_to_insert(&self) -> Option<usize> {
                    self.nest_ref().nested_check_single_rows();
                    Some(1)
                }
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T,)+ Tab> Insertable<Tab> for ($($T,)+)
                where
                    tuplities::neplety!($($T),+): nested::NestedInsertable<Tab>,
                    <tuplities::neplety!($($T),+) as nested::NestedInsertable<Tab>>::Values: FlattenNestedTuple,
                {
                    type Values = ValuesClause<<<tuplities::neplety!($($T),+) as nested::NestedInsertable<Tab>>::Values as FlattenNestedTuple>::Flattened, Tab>;

                    fn values(self) -> Self::Values {
                        ValuesClause::new(self.nest().nested_values().flatten())
                    }
                }
            }

            // that isn't supported by the derive yet?
            // fake_variadic! {
            //     $Tuple ->
                impl<'a, $($T,)+ Tab> Insertable<Tab> for &'a ($($T,)+)
                where
                    ($(&'a $T,)+): Insertable<Tab>,
                {
                    type Values = <($(&'a $T,)+) as Insertable<Tab>>::Values;

                    fn values(self) -> Self::Values {
                        ($(&self.$idx,)+).values()
                    }
                }
//            }

            impl<$($T,)+ Tab, __DB> InsertValues<__DB, Tab> for ($($T,)+)
            where
                Tab: Table,
                __DB: Backend,
                Self: QueryFragment<__DB>,
                for<'b> tuplities::neplety!($(&'b $T),+): nested::NestedInsertValues<'b, __DB, Tab>,
            {
                fn column_names(&self, out: AstPass<'_, '_, __DB>) -> QueryResult<()> {
                    self.nest_ref().nested_column_names(out, false)
                }
            }

            impl<__T, $($ST,)* Tab> Insertable<Tab> for InsertableOptionHelper<__T, ($($ST,)*)>
            where
                __T: Insertable<Tab>,
                __T::Values: Default,
            {
                type Values = __T::Values;

                fn values(self) -> Self::Values {
                    self.0.map(|v| v.values()).unwrap_or_default()
                }
            }

            // not possible to use diagnostic::do_not_recommend to hide the tuple impls
            // yet as it gives worse error messages
            // (doesn't show anymore which tuple element doesn't implement the trait)
            impl<$($T,)+ QS> SelectableExpression<QS> for ($($T,)+) where
                tuplities::neplety!($($T),+): nested::NestedSelectableExpression<QS>,
                ($($T,)+): AppearsOnTable<QS>,
            {
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T,)+ QS> AppearsOnTable<QS> for ($($T,)+) where
                    tuplities::neplety!($($T),+): nested::NestedAppearsOnTable<QS>,
                    ($($T,)+): Expression,
                {
                }
            }

            #[cfg(any(feature = "__sqlite-shared", feature = "postgres_backend", feature = "mysql_backend", feature = "mariadb_backend"))]
            impl<$($T,)+  __DB> BatchValueHelper<__DB> for ($($T,)+)
            where
                __DB: Backend,
                for<'b> tuplities::neplety!($(&'b $T),+): nested::NestedBatchValueHelper<'b, __DB>,
            {
                fn assign<'b>(&'b self, out: AstPass<'_, 'b, __DB>) -> QueryResult<()> {
                    self.nest_ref().nested_assign(out, true)
                }
                fn column_name<'b>(&'b self, out: AstPass<'_, 'b, __DB>) -> QueryResult<()> {
                    self.nest_ref().nested_column_name(out, true)
                }
                fn bind_value<'b>(&'b self, out: AstPass<'_, 'b, __DB>) -> QueryResult<()> {
                    self.nest_ref().nested_bind_value(out, true)
                }
            }

            #[cfg(any(feature = "__sqlite-shared", feature = "postgres_backend", feature = "mysql_backend", feature = "mariadb_backend"))]
            impl<$($T,)+ $($ST,)+ __DB> BatchKeyHelper<($($ST,)*), __DB> for ($($T,)+)
            where
                __DB: Backend,
                for<'b> tuplities::neplety!($(&'b $T),+): nested::NestedBatchKeyHelper<'b, tuplities::neplety!($($ST),+), __DB>,
                tuplities::neplety!($($T),+): for<'b> nested::NestedBatchKeyAssign<'b, tuplities::neplety!($(&'b $ST),+), __DB>,
            {
                fn bind_value<'b>(&'b self, out: AstPass<'_, 'b, __DB>) -> QueryResult<()> {
                    <_ as nested::NestedBatchKeyHelper<'b, tuplities::neplety!($($ST),+), __DB>>::nested_bind_value(self.nest_ref(), out, true)
                }

                fn column_name<'b>(&'b self, out: AstPass<'_, 'b, __DB>) -> QueryResult<()> {
                    <_ as nested::NestedBatchKeyHelper<'b, tuplities::neplety!($($ST),+), __DB>>::nested_column_name(self.nest_ref(), out, true)
                }

                fn assign<'b>(pk: &'b ($($ST,)+), out: AstPass<'_, 'b, __DB>) -> QueryResult<()> {
                    <tuplities::neplety!($($T),+) as nested::NestedBatchKeyAssign<'b, _, __DB>>::nested_assign(pk.nest_ref(), out, true)
                }
            }

            impl<$($T,)* W> crate::query_builder::update_statement::private::AllowFilterForUpdate<crate::query_builder::where_clause::WhereClause<W>>
                for ($($T,)*)
            where tuplities::neplety!($($T),+): nested::NestedAllowFilterForUpdate<crate::query_builder::where_clause::WhereClause<W>>,
            {
            }

            impl<'a, $($T,)* DB> crate::query_builder::update_statement::private::AllowFilterForUpdate<crate::query_builder::where_clause::BoxedWhereClause<'a, DB>>
                for ($($T,)*)
            where
                DB: crate::backend::Backend,
                tuplities::neplety!($($T),+): nested::NestedAllowFilterForUpdate<crate::query_builder::where_clause::BoxedWhereClause<'a, DB>>,
            {
            }

            impl<'a, $($T,)*> crate::query_builder::update_statement::changeset::IntoOwned for ($(&'a $T,)*)
            where
                tuplities::neplety!($(&'a $T),+): nested::NestedIntoOwned,
                <tuplities::neplety!($(&'a $T),+) as nested::NestedIntoOwned>::Owned: FlattenNestedTuple,
            {
                type Owned = <<tuplities::neplety!($(&'a $T),+) as nested::NestedIntoOwned>::Owned as FlattenNestedTuple>::Flattened;

                fn into_owned(self) -> Self::Owned {
                    self.nest().nested_into_owned().flatten()
                }
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T,)+> AsChangeset for ($($T,)+) where
                    tuplities::neplety!($($T),+): nested::NestedAsChangeset,
                    <tuplities::neplety!($($T),+) as nested::NestedAsChangeset>::Target: QuerySource,
                    <tuplities::neplety!($($T),+) as nested::NestedAsChangeset>::Changeset: FlattenNestedTuple,
                {
                    type Target = <tuplities::neplety!($($T),+) as nested::NestedAsChangeset>::Target;
                    type Changeset = <<tuplities::neplety!($($T),+) as nested::NestedAsChangeset>::Changeset as FlattenNestedTuple>::Flattened;

                    fn as_changeset(self) -> Self::Changeset {
                        self.nest().nested_as_changeset().flatten()
                    }
                }
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T,)+ Parent> BelongsTo<Parent> for ($($T,)+) where
                    T: BelongsTo<Parent>,
                {
                    type ForeignKey = T::ForeignKey;
                    type ForeignKeyColumn = T::ForeignKeyColumn;

                    fn foreign_key(&self) -> Option<&Self::ForeignKey> {
                        self.0.foreign_key()
                    }

                    fn foreign_key_column() -> Self::ForeignKeyColumn {
                        T::foreign_key_column()
                    }
                }
            }

            impl<$($T,)+ Next> TupleAppend<Next> for ($($T,)+) {
                type Output = ($($T,)+ Next);

                #[allow(non_snake_case)]
                fn tuple_append(self, next: Next) -> Self::Output {
                    let ($($T,)+) = self;
                    ($($T,)+ next)
                }
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T: 'static,)+> SqlType for ($($T,)+)
                where tuplities::neplety!($($T),+): NestedSqlType,
                {
                    type IsNull = <tuplities::neplety!($($T),+) as NestedSqlType>::IsNull;
                }
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T,)* __DB, $($ST,)*> Queryable<($($ST,)*), __DB> for ($($T,)*)
                where __DB: Backend,
                      Self: FromStaticSqlRow<($($ST,)*), __DB>,
                {
                    type Row = Self;

                    fn build(row: Self::Row) -> deserialize::Result<Self> {
                        Ok(row)
                    }
                }
            }

            // That's unfortunally not supported yet
            // fake_variadic! {
            //     $Tuple ->
                impl<__T, $($ST,)*  __DB> FromStaticSqlRow<Nullable<($($ST,)*)>, __DB> for Option<__T> where
                    __DB: Backend,
                ($($ST,)*): SqlType,
                    __T: FromSqlRow<($($ST,)*), __DB>,
                {

                    #[allow(non_snake_case, unused_variables, unused_mut)]
                    fn build_from_row<'a>(row: &impl Row<'a, __DB>)
                                          -> deserialize::Result<Self>
                    {
                        match <__T as FromSqlRow<($($ST,)*), __DB>>::build_from_row(row) {
                            Ok(v) => Ok(Some(v)),
                            Err(e) if e.is::<crate::result::UnexpectedNullError>() => Ok(None),
                            Err(e) => Err(e)
                        }
                    }
                }
            //}

            // That's unfortunally not supported yet
            // fake_variadic! {
            //     $Tuple ->
                impl<__T,  __DB, $($ST,)*> Queryable<Nullable<($($ST,)*)>, __DB> for Option<__T>
                where __DB: Backend,
                      Self: FromStaticSqlRow<Nullable<($($ST,)*)>, __DB>,
                ($($ST,)*): SqlType,
                {
                    type Row = Self;

                    fn build(row: Self::Row) -> deserialize::Result<Self> {
                        Ok(row)
                    }
                }
            //}

            impl<$($T,)*> TupleSize for ($($T,)*)
            where tuplities::neplety!($($T),+): nested::NestedTupleSize,
            {
                const SIZE: usize = <tuplities::neplety!($($T),+) as nested::NestedTupleSize>::SIZE;
            }

            impl<$($T,)*> TupleSize for Nullable<($($T,)*)>
            where
                tuplities::neplety!($($T),+): nested::NestedTupleSize,
                ($($T,)*): SqlType,
            {
                const SIZE: usize = <tuplities::neplety!($($T),+) as nested::NestedTupleSize>::SIZE;
            }

            fake_variadic! {
                $Tuple ->
                impl<$($T,)* __DB> QueryMetadata<($($T,)*)> for __DB
                where __DB: nested::NestedQueryMetadata<tuplities::neplety!($($T),+)>,
                {
                    fn row_metadata(lookup: &mut Self::MetadataLookup, row: &mut Vec<Option<__DB::TypeMetadata>>) {
                        <__DB as nested::NestedQueryMetadata<tuplities::neplety!($($T),+)>>::nested_row_metadata(lookup, row);
                    }
                }
            }

            // That's unfortunally not supported yet
            // fake_variadic! {
            //     $Tuple ->
                impl<$($T,)* __DB> QueryMetadata<Nullable<($($T,)*)>> for __DB
                where __DB: nested::NestedQueryMetadata<tuplities::neplety!($($T),+)>,
                {
                    fn row_metadata(lookup: &mut Self::MetadataLookup, row: &mut Vec<Option<__DB::TypeMetadata>>) {
                        <__DB as nested::NestedQueryMetadata<tuplities::neplety!($($T),+)>>::nested_row_metadata(lookup, row);
                    }
                }
            //}

            fake_variadic! {
                $Tuple ->
                impl<$($T,)* __DB> deserialize::QueryableByName< __DB> for ($($T,)*)
                where
                    __DB: Backend,
                    tuplities::neplety!($($T),+): nested::NestedQueryableByName<__DB>,
                {
                    fn build<'a>(row: &impl NamedRow<'a, __DB>) -> deserialize::Result<Self> {
                        Ok(<tuplities::neplety!($($T),+) as nested::NestedQueryableByName<__DB>>::nested_build(row)?.flatten())
                    }
                }
            }

            #[diagnostic::do_not_recommend]
            impl<__T, $($ST,)* __DB> CompatibleType<__T, __DB> for ($($ST,)*)
            where
                __DB: Backend,
                tuplities::neplety!($($ST),+): nested::NestedCompatibleTupleElement,
                <tuplities::neplety!($($ST),+) as nested::NestedCompatibleTupleElement>::SqlType: FlattenNestedTuple,
                __T: FromSqlRow<<<tuplities::neplety!($($ST),+) as nested::NestedCompatibleTupleElement>::SqlType as FlattenNestedTuple>::Flattened, __DB>,
            {
                type SqlType = <<tuplities::neplety!($($ST),+) as nested::NestedCompatibleTupleElement>::SqlType as FlattenNestedTuple>::Flattened;
            }

            impl<__T, $($ST,)* __DB> CompatibleType<Option<__T>, __DB> for Nullable<($($ST,)*)>
            where
                __DB: Backend,
                ($($ST,)*): CompatibleType<__T, __DB>
            {
                type SqlType = Nullable<<($($ST,)*) as CompatibleType<__T, __DB>>::SqlType>;
            }

            impl<$($ST,)*> SqlTypeLikeMarker for ($($ST,)*)
            where
                tuplities::neplety!($($ST),+): nested::NestedSqlTypeLike,
                <tuplities::neplety!($($ST),+) as nested::NestedSqlTypeLike>::SqlType: FlattenNestedTuple,
            {
                type SqlType = <<tuplities::neplety!($($ST),+) as nested::NestedSqlTypeLike>::SqlType as FlattenNestedTuple>::Flattened;
            }

            impl<$($ST,)*> SqlTypeLikeMarker for Nullable<($($ST,)*)>
            where ($($ST,)*): SqlTypeLikeMarker
            {
                type SqlType = Nullable<<($($ST,)*) as SqlTypeLikeMarker>::SqlType>;
            }
        )+
    }
}

macro_rules! impl_from_sql_row {
    (($T1: ident,), ($ST1: ident,)) => {
        impl_from_sql_row!(@static fake_variadic ($T1,), ($ST1,));
    };
    (($T1: ident, $($T: ident,)+), ($ST1: ident, $($ST: ident,)+)) => {
        #[cfg_attr(diesel_docsrs, doc(hidden))]
        #[diagnostic::do_not_recommend]
        impl<$T1, $($T,)* $($ST,)* __DB> FromSqlRow<($($ST,)* crate::sql_types::Untyped,), __DB> for ($($T,)* $T1,)
        where
            __DB: Backend,
            tuplities::neplety!($($T,)* $T1): nested::NestedFromSqlRow<tuplities::neplety!($($ST,)* crate::sql_types::Untyped), __DB>,
        {
            fn build_from_row<'a>(full_row: &impl Row<'a, __DB>) -> deserialize::Result<Self> {
                Ok(<tuplities::neplety!($($T,)* $T1) as nested::NestedFromSqlRow<tuplities::neplety!($($ST,)* crate::sql_types::Untyped), __DB>>::nested_build(full_row, 0)?.flatten())
            }
        }

        impl_from_sql_row!(@static hidden ($($T,)* $T1,), ($($ST,)* $ST1,));
    };
    (@static $doc:ident ($($T: ident,)+), ($($ST: ident,)+)) => {
        #[cfg_attr(diesel_docsrs, doc($doc))]
        impl<$($T,)+ $($ST,)+ __DB> FromStaticSqlRow<($($ST,)+), __DB> for ($($T,)+)
        where
            __DB: Backend,
            tuplities::neplety!($($T),+): nested::NestedFromStaticSqlRow<tuplities::neplety!($($ST),+), __DB>,
        {
            fn build_from_row<'a>(full_row: &impl Row<'a, __DB>) -> deserialize::Result<Self> {
                Ok(<tuplities::neplety!($($T),+) as nested::NestedFromStaticSqlRow<tuplities::neplety!($($ST),+), __DB>>::nested_build(full_row, 0)?.flatten())
            }
        }
    };
}

crate::for_each_tuple!(tuple_impls);
