use core::marker::PhantomData;

use super::FunctionCall;
use super::private::TableFunctionRelation;
use crate::backend::Backend;
use crate::expression::subselect::{SubselectFieldGrouping, SubselectGroupBy};
use crate::expression::{
    AppearsOnTable, Expression, SelectableExpression, ValidGrouping, is_aggregate,
};
use crate::query_builder::{
    AstPass, FromClause, NoFromClause, QueryFragment, QueryId, SelectStatement,
};
use crate::query_source::joins::{Inner, Join, JoinOn, LeftOuter};
use crate::query_source::peano_numbers::{Never, Once, Plus};
use crate::query_source::private::Pick;
use crate::query_source::{Alias, AliasSource, AppearsInFromClause, QueryRelation, QuerySource};
use crate::result::QueryResult;
use crate::sql_types::BigInt;

/// A call without an ordinality column.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, QueryId)]
pub struct NoOrdinality;

/// A call with an ordinality column.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, QueryId)]
pub struct WithOrdinality;

/// The `bigint` position of a row returned by a function call.
#[derive(Debug, Clone, Copy, QueryId)]
pub struct Ordinality<Relation>(PhantomData<Relation>);

impl<Relation> Ordinality<Relation> {
    pub(crate) fn new() -> Self {
        Self(PhantomData)
    }
}

impl<Relation> Expression for Ordinality<Relation> {
    type SqlType = BigInt;
}

impl<Relation, Database> QueryFragment<Database> for Ordinality<Relation>
where
    Database: Backend,
    Relation: TableFunctionRelation,
{
    fn walk_ast<'query>(
        &'query self,
        mut output: AstPass<'_, 'query, Database>,
    ) -> QueryResult<()> {
        output.push_identifier(Relation::name())?;
        output.push_sql(".");
        output.push_identifier("ordinality")
    }
}

impl<Relation> ValidGrouping<()> for Ordinality<Relation> {
    type IsAggregate = is_aggregate::No;
}

impl<Relation> ValidGrouping<Self> for Ordinality<Relation> {
    type IsAggregate = is_aggregate::Yes;
}

impl<Relation, GroupBy, From> ValidGrouping<SubselectGroupBy<GroupBy, From>>
    for Ordinality<Relation>
where
    From: TableFunctionColumnCount<OrdinalityOf<Relation>>,
    From::Count: SubselectFieldGrouping<Self, GroupBy>,
{
    type IsAggregate = <From::Count as SubselectFieldGrouping<Self, GroupBy>>::IsAggregate;
}

/// Identifies an ordinality column by its naming relation.
#[doc(hidden)]
#[derive(Debug)]
pub struct OrdinalityOf<Relation>(PhantomData<Relation>);

/// Identifies a member column of a named `ROWS FROM` item.
#[doc(hidden)]
#[derive(Debug)]
pub struct RowsFromMember<NamingRelation, MemberRelation>(
    PhantomData<(NamingRelation, MemberRelation)>,
);

/// Counts occurrences of a table-function-only column.
#[doc(hidden)]
pub trait TableFunctionColumnCount<Key> {
    type Count;
}

impl<Relation, Key> TableFunctionColumnCount<Key> for Relation
where
    Relation: QueryRelation,
{
    type Count = Never;
}

impl<Source, Key> TableFunctionColumnCount<Key> for Alias<Source>
where
    Source: AliasSource,
{
    type Count = Never;
}

impl<Key> TableFunctionColumnCount<Key> for NoFromClause {
    type Count = Never;
}

impl<Relation, OtherRelation, Call, LateralMode>
    TableFunctionColumnCount<OrdinalityOf<OtherRelation>>
    for FunctionCall<Relation, Call, LateralMode, NoOrdinality>
{
    type Count = Never;
}

impl<Relation, OtherRelation, Call, LateralMode>
    TableFunctionColumnCount<OrdinalityOf<OtherRelation>>
    for FunctionCall<Relation, Call, LateralMode, WithOrdinality>
where
    Relation: AppearsInFromClause<OtherRelation>,
{
    type Count = <Relation as AppearsInFromClause<OtherRelation>>::Count;
}

impl<Relation, Call, LateralMode, OrdinalityMode, NamingRelation, MemberRelation>
    TableFunctionColumnCount<RowsFromMember<NamingRelation, MemberRelation>>
    for FunctionCall<Relation, Call, LateralMode, OrdinalityMode>
{
    type Count = Never;
}

impl<Left, Right, Kind, Key> TableFunctionColumnCount<Key> for Join<Left, Right, Kind>
where
    Left: QuerySource + TableFunctionColumnCount<Key>,
    Right: QuerySource + TableFunctionColumnCount<Key>,
    Left::Count: Plus<Right::Count>,
{
    type Count = <Left::Count as Plus<Right::Count>>::Output;
}

impl<Source, Predicate, Key> TableFunctionColumnCount<Key> for JoinOn<Source, Predicate>
where
    Source: TableFunctionColumnCount<Key>,
{
    type Count = Source::Count;
}

impl<Source, Key> TableFunctionColumnCount<Key> for FromClause<Source>
where
    Source: QuerySource + TableFunctionColumnCount<Key>,
{
    type Count = Source::Count;
}

impl<Source, Key> TableFunctionColumnCount<Key> for SelectStatement<FromClause<Source>>
where
    Source: QuerySource + TableFunctionColumnCount<Key>,
{
    type Count = Source::Count;
}

pub trait SelectMemberCount<MemberCount> {
    type Count;
}

impl<MemberCount> SelectMemberCount<MemberCount> for Once {
    type Count = MemberCount;
}

impl<MemberCount> SelectMemberCount<MemberCount> for Never {
    type Count = Never;
}

impl<Relation, Source> AppearsOnTable<Source> for Ordinality<Relation> where
    Source: TableFunctionColumnCount<OrdinalityOf<Relation>, Count = Once>
{
}

impl<Relation, NamingRelation, Call, LateralMode>
    SelectableExpression<FunctionCall<NamingRelation, Call, LateralMode, WithOrdinality>>
    for Ordinality<Relation>
where
    Self: AppearsOnTable<FunctionCall<NamingRelation, Call, LateralMode, WithOrdinality>>,
{
}

impl<Relation, Left, Right> SelectableExpression<Join<Left, Right, Inner>> for Ordinality<Relation>
where
    Self: AppearsOnTable<Join<Left, Right, Inner>>,
    Left: QuerySource + TableFunctionColumnCount<OrdinalityOf<Relation>>,
    Right: QuerySource + TableFunctionColumnCount<OrdinalityOf<Relation>>,
    (Left::Count, Right::Count): Pick<Left, Right>,
    Self: SelectableExpression<<(Left::Count, Right::Count) as Pick<Left, Right>>::Selection>,
{
}

impl<Relation, Left, Right> SelectableExpression<Join<Left, Right, LeftOuter>>
    for Ordinality<Relation>
where
    Self: AppearsOnTable<Join<Left, Right, LeftOuter>> + SelectableExpression<Left>,
    Left: QuerySource,
    Right: QuerySource + TableFunctionColumnCount<OrdinalityOf<Relation>, Count = Never>,
{
}

impl<Relation, Source, Predicate> SelectableExpression<JoinOn<Source, Predicate>>
    for Ordinality<Relation>
where
    Self: SelectableExpression<Source> + AppearsOnTable<JoinOn<Source, Predicate>>,
{
}

impl<Relation, Source> SelectableExpression<SelectStatement<FromClause<Source>>>
    for Ordinality<Relation>
where
    Source: QuerySource,
    Self: SelectableExpression<Source> + AppearsOnTable<SelectStatement<FromClause<Source>>>,
{
}
