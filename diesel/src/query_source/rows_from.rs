use core::marker::PhantomData;

use crate::backend::{Backend, sql_dialect};
use crate::expression::subselect::{SubselectFieldGrouping, SubselectGroupBy};
use crate::expression::{AppearsOnTable, Expression, SelectableExpression, ValidGrouping};
use crate::query_builder::{
    AsQuery, AstPass, FromClause, NoFromClause, QueryFragment, QueryId, SelectStatement,
};
use crate::query_dsl::{InternalJoinDsl, QueryDsl, RunQueryDslSupport};
use crate::query_source::function_call::private::{
    Lateral, Outer, SelectMemberCount, TableFunctionRelation, ValidArguments,
};
use crate::query_source::function_call::{
    BaseTypeColumnAlias, ColumnAliases, ColumnDefinitions, CorrelatedDsl, FunctionCall,
    NoOrdinality, Ordinality, OrdinalityOf, RowsFromMember, TableFunction,
    TableFunctionColumnCount, WithOrdinality,
};
use crate::query_source::joins::{AppendSelection, JoinTo, OnClauseWrapper, ToInnerJoin};
use crate::query_source::{
    Alias, AliasSource, AppearsInFromClause, Never, Once, Plus, QueryRelation, QueryRelationField,
    QuerySource,
};
use crate::result::{Error, QueryResult};
use crate::sql_types::IntoNullable;

/// Zips table functions together, padding shorter members with `NULL`.
#[derive(Debug, Clone, Copy, QueryId)]
pub struct RowsFrom<Members, LateralScope = NoFromClause, OrdinalityMode = NoOrdinality> {
    members: Members,
    marker: PhantomData<(LateralScope, OrdinalityMode)>,
}

/// Zips base-type and record functions into one PostgreSQL `FROM` item.
pub fn rows_from<Members: private::Members>(members: Members) -> RowsFrom<Members> {
    RowsFrom {
        members,
        marker: PhantomData,
    }
}

/// A nullable member column of a `ROWS FROM` item.
#[derive(Debug, Clone, Copy, QueryId)]
pub struct RowsFromField<NamingRelation, Column> {
    marker: PhantomData<(NamingRelation, Column)>,
}

impl<NamingRelation, Column> RowsFromField<NamingRelation, Column> {
    fn new() -> Self {
        Self {
            marker: PhantomData,
        }
    }
}

impl<Members, LateralScope, OrdinalityMode> RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Members: private::Members,
{
    /// Selects a member's nullable column.
    pub fn member<Column>(
        &self,
        _column: Column,
    ) -> RowsFromField<Members::NamingRelation, Column> {
        RowsFromField::new()
    }

    /// Adds a one-based `ordinality` column.
    pub fn with_ordinality(self) -> RowsFrom<Members, LateralScope, WithOrdinality> {
        RowsFrom {
            members: self.members,
            marker: PhantomData,
        }
    }

    /// Refers to this item's `ordinality` column.
    pub fn ordinality(&self) -> Ordinality<Members::NamingRelation> {
        Ordinality::new()
    }

    /// Names this item after an alias of its first member's relation.
    pub fn aliased<Source>(
        self,
        _alias: Alias<Source>,
    ) -> RowsFrom<AliasedMembers<Members, Source>, LateralScope, OrdinalityMode>
    where
        Source: AliasSource<Target = Members::NamingRelation>,
        Alias<Source>: TableFunctionRelation,
    {
        RowsFrom {
            members: AliasedMembers {
                members: self.members,
                marker: PhantomData,
            },
            marker: PhantomData,
        }
    }
}

impl<Members, OrdinalityMode> RowsFrom<Members, NoFromClause, OrdinalityMode> {
    /// Supplies the join predicate for this item.
    pub fn on<Predicate>(self, predicate: Predicate) -> OnClauseWrapper<Self, Predicate> {
        OnClauseWrapper::new(self, predicate)
    }

    /// Builds a subselect with arguments checked against its enclosing query.
    pub fn correlated(self) -> <Self as CorrelatedDsl>::Output
    where
        Self: CorrelatedDsl<
            Output = crate::query_source::CorrelatedSelect<
                SelectStatement<FromClause<RowsFrom<Members, Outer, OrdinalityMode>>>,
                Self,
            >,
        >,
        RowsFrom<Members, Outer, OrdinalityMode>: QuerySource,
    {
        crate::query_source::CorrelatedSelect::new(SelectStatement::simple(RowsFrom {
            members: self.members,
            marker: PhantomData,
        }))
    }

    pub(crate) fn lateral(self) -> RowsFrom<Members, Lateral, OrdinalityMode> {
        RowsFrom {
            members: self.members,
            marker: PhantomData,
        }
    }
}

impl<Members, LateralScope, OrdinalityMode> crate::query_source::WithOrdinalityDsl
    for RowsFrom<Members, LateralScope, OrdinalityMode>
{
    type Output = RowsFrom<Members, LateralScope, WithOrdinality>;
}

impl<Members, LateralScope, OrdinalityMode> crate::query_source::OrdinalityDsl
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Members: private::Members,
{
    type Output = Ordinality<Members::NamingRelation>;
}

#[doc(hidden)]
pub trait MemberDsl<Column> {
    type Output;
}

impl<Members, LateralScope, OrdinalityMode, Column> crate::query_source::MemberDsl<Column>
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Members: private::Members,
{
    type Output = RowsFromField<Members::NamingRelation, Column>;
}

#[doc(hidden)]
pub trait AliasedDsl<Alias> {
    type Output;
}

impl<Members, LateralScope, OrdinalityMode, Source> crate::query_source::AliasedDsl<Alias<Source>>
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Members: private::Members,
    Source: AliasSource<Target = Members::NamingRelation>,
    Alias<Source>: TableFunctionRelation,
{
    type Output = RowsFrom<AliasedMembers<Members, Source>, LateralScope, OrdinalityMode>;
}

impl<V, F, L, OrdinalityMode, Source> crate::query_source::AliasedDsl<Alias<Source>>
    for crate::query_source::FunctionCall<V, F, L, OrdinalityMode>
where
    V: crate::query_source::View,
    Source: AliasSource<Target = V>,
{
    type Output = crate::query_source::FunctionCall<Alias<Source>, F, L, OrdinalityMode>;
}

impl<Members, OrdinalityMode> CorrelatedDsl for RowsFrom<Members, NoFromClause, OrdinalityMode>
where
    RowsFrom<Members, Outer, OrdinalityMode>: QuerySource,
{
    type Output = crate::query_source::CorrelatedSelect<
        SelectStatement<FromClause<RowsFrom<Members, Outer, OrdinalityMode>>>,
        Self,
    >;
}

/// The member tuple with an outer relation alias.
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct AliasedMembers<Members, Source> {
    members: Members,
    marker: PhantomData<Source>,
}

impl<Members: QueryId, Source: 'static> QueryId for AliasedMembers<Members, Source> {
    type QueryId = AliasedMembers<Members::QueryId, Source>;
    const HAS_STATIC_QUERY_ID: bool = Members::HAS_STATIC_QUERY_ID;
}

impl<Members, LateralScope, OrdinalityMode> QuerySource
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Members: private::Members + private::Selection<Members::NamingRelation>,
    Members::Arguments: crate::expression::NonAggregate,
    LateralScope: ValidArguments<Members::Arguments>,
    Self: Clone,
    Members::Output: SelectableExpression<Self>,
{
    type FromClause = Self;
    type DefaultSelection = Members::Output;
    fn from_clause(&self) -> Self {
        self.clone()
    }
    fn default_selection(&self) -> Self::DefaultSelection {
        Members::selection()
    }
}

impl<Members, LateralScope, OrdinalityMode> AsQuery
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Self: QuerySource,
    <Self as QuerySource>::DefaultSelection: ValidGrouping<()>,
{
    type SqlType = <<Self as QuerySource>::DefaultSelection as Expression>::SqlType;
    type Query = SelectStatement<FromClause<Self>>;
    fn as_query(self) -> Self::Query {
        SelectStatement::simple(self)
    }
}

impl<Members, LateralScope, OrdinalityMode, Relation> AppearsInFromClause<Relation>
    for RowsFrom<Members, LateralScope, OrdinalityMode>
{
    type Count = Never;
}

impl<Members, LateralScope, Relation> TableFunctionColumnCount<OrdinalityOf<Relation>>
    for RowsFrom<Members, LateralScope, NoOrdinality>
{
    type Count = Never;
}
impl<Members, LateralScope, Relation> TableFunctionColumnCount<OrdinalityOf<Relation>>
    for RowsFrom<Members, LateralScope, WithOrdinality>
where
    Members: private::Members,
    Members::NamingRelation: AppearsInFromClause<Relation>,
{
    type Count = <Members::NamingRelation as AppearsInFromClause<Relation>>::Count;
}
impl<Members, LateralScope, OrdinalityMode, NamingRelation, MemberRelation>
    TableFunctionColumnCount<RowsFromMember<NamingRelation, MemberRelation>>
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Members: private::Members + private::CountMembers<MemberRelation>,
    Members::NamingRelation: AppearsInFromClause<NamingRelation>,
    <Members::NamingRelation as AppearsInFromClause<NamingRelation>>::Count:
        SelectMemberCount<Members::Count>,
{
    type Count = <<Members::NamingRelation as AppearsInFromClause<NamingRelation>>::Count as SelectMemberCount<Members::Count>>::Count;
}

impl<Members, LateralScope, OrdinalityMode, Database> QueryFragment<Database>
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Database: Backend,
    Self: QueryFragment<Database, Database::TableFunctionSyntax>,
{
    fn walk_ast<'query>(&'query self, out: AstPass<'_, 'query, Database>) -> QueryResult<()> {
        <Self as QueryFragment<Database, Database::TableFunctionSyntax>>::walk_ast(self, out)
    }
}
impl<Members, LateralScope, OrdinalityMode, Database>
    QueryFragment<Database, sql_dialect::table_function_syntax::PgLikeTableFunctions>
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Database: Backend,
    Members: private::Members + private::RenderMembers<Database>,
    OrdinalityMode: crate::query_source::function_call::private::OrdinalityMode,
{
    fn walk_ast<'query>(&'query self, mut out: AstPass<'_, 'query, Database>) -> QueryResult<()> {
        out.push_sql("ROWS FROM (");
        self.members.walk_members(out.reborrow())?;
        out.push_sql(")");
        if OrdinalityMode::ENABLED {
            out.push_sql(" WITH ORDINALITY");
        }
        out.push_sql(" AS ");
        out.push_identifier(Members::NamingRelation::name())?;
        out.push_sql("(");
        self.members.walk_names(out.reborrow())?;
        if OrdinalityMode::ENABLED {
            out.push_sql(", ");
            out.push_identifier("ordinality")?;
        }
        out.push_sql(")");
        Ok(())
    }
}

impl<NamingRelation, Column> Expression for RowsFromField<NamingRelation, Column>
where
    Column: Expression,
    Column::SqlType: IntoNullable<Nullable: crate::expression::TypedExpressionType>,
{
    type SqlType = <Column::SqlType as IntoNullable>::Nullable;
}
impl<NamingRelation, Column, Source> AppearsOnTable<Source>
    for RowsFromField<NamingRelation, Column>
where
    Column: QueryRelationField,
    Self: Expression,
    Source: TableFunctionColumnCount<
            RowsFromMember<NamingRelation, Column::QueryRelation>,
            Count = Once,
        > + AppearsInFromClause<NamingRelation, Count = Never>,
{
}
impl<NamingRelation, Column, Source> SelectableExpression<Source>
    for RowsFromField<NamingRelation, Column>
where
    Self: AppearsOnTable<Source>,
{
}
impl<NamingRelation, Column> ValidGrouping<()> for RowsFromField<NamingRelation, Column> {
    type IsAggregate = crate::expression::is_aggregate::No;
}

impl<NamingRelation, Column> ValidGrouping<Self> for RowsFromField<NamingRelation, Column> {
    type IsAggregate = crate::expression::is_aggregate::Yes;
}

impl<NamingRelation, Column, GroupBy, From> ValidGrouping<SubselectGroupBy<GroupBy, From>>
    for RowsFromField<NamingRelation, Column>
where
    Column: QueryRelationField,
    From: TableFunctionColumnCount<RowsFromMember<NamingRelation, Column::QueryRelation>>,
    From::Count: SubselectFieldGrouping<Self, GroupBy>,
{
    type IsAggregate = <From::Count as SubselectFieldGrouping<Self, GroupBy>>::IsAggregate;
}

impl<NamingRelation, Column, Database> QueryFragment<Database>
    for RowsFromField<NamingRelation, Column>
where
    Database: Backend,
    NamingRelation: TableFunctionRelation,
    Column: QueryRelationField,
    Column::QueryRelation: TableFunctionRelation,
{
    fn walk_ast<'query>(&'query self, mut out: AstPass<'_, 'query, Database>) -> QueryResult<()> {
        out.push_identifier(NamingRelation::name())?;
        out.push_sql(".");
        private::walk_name::<Column, Database>(out)
    }
}

impl<Members, LateralScope, OrdinalityMode> QueryDsl
    for RowsFrom<Members, LateralScope, OrdinalityMode>
{
}
impl<Members, LateralScope, OrdinalityMode> RunQueryDslSupport
    for RowsFrom<Members, LateralScope, OrdinalityMode>
{
}
impl<Members, LateralScope, OrdinalityMode> ToInnerJoin
    for RowsFrom<Members, LateralScope, OrdinalityMode>
{
    type InnerJoin = Self;
}
impl<Members, LateralScope, OrdinalityMode, Selection> AppendSelection<Selection>
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Self: QuerySource,
{
    type Output = (<Self as QuerySource>::DefaultSelection, Selection);
    fn append_selection(&self, selection: Selection) -> Self::Output {
        (self.default_selection(), selection)
    }
}
impl<Members, LateralScope, OrdinalityMode, Right, Predicate>
    JoinTo<OnClauseWrapper<Right, Predicate>> for RowsFrom<Members, LateralScope, OrdinalityMode>
{
    type FromClause = Right;
    type OnClause = Predicate;
    fn join_target(right: OnClauseWrapper<Right, Predicate>) -> (Right, Predicate) {
        (right.source, right.on)
    }
}
impl<Members, LateralScope, OrdinalityMode, Right, Kind, Predicate>
    InternalJoinDsl<Right, Kind, Predicate> for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Self: AsQuery,
    <Self as AsQuery>::Query: InternalJoinDsl<Right, Kind, Predicate>,
{
    type Output = <<Self as AsQuery>::Query as InternalJoinDsl<Right, Kind, Predicate>>::Output;
    fn join(self, right: Right, kind: Kind, predicate: Predicate) -> Self::Output {
        self.as_query().join(right, kind, predicate)
    }
}

macro_rules! delegate_method {
    ($trait_name:ident, $method:ident, $argument:ident) => {
        impl<Members, LateralScope, OrdinalityMode, Argument: Expression>
            crate::query_dsl::methods::$trait_name<Argument>
            for RowsFrom<Members, LateralScope, OrdinalityMode>
        where
            Self: AsQuery,
            <Self as AsQuery>::Query: crate::query_dsl::methods::$trait_name<Argument>,
        {
            type Output = <<Self as AsQuery>::Query as crate::query_dsl::methods::$trait_name<
                Argument,
            >>::Output;
            fn $method(self, $argument: Argument) -> Self::Output {
                self.as_query().$method($argument)
            }
        }
    };
}
delegate_method!(SelectDsl, select, selection);
delegate_method!(FilterDsl, filter, predicate);
delegate_method!(OrFilterDsl, or_filter, predicate);
delegate_method!(OrderDsl, order, ordering);
delegate_method!(ThenOrderDsl, then_order_by, ordering);
delegate_method!(GroupByDsl, group_by, grouping);
#[cfg(feature = "postgres_backend")]
delegate_method!(DistinctOnDsl, distinct_on, selection);

impl<Members, LateralScope, OrdinalityMode> crate::query_dsl::methods::DistinctDsl
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Self: AsQuery,
    <Self as AsQuery>::Query: crate::query_dsl::methods::DistinctDsl,
{
    type Output = <<Self as AsQuery>::Query as crate::query_dsl::methods::DistinctDsl>::Output;
    fn distinct(self) -> Self::Output {
        crate::query_dsl::methods::DistinctDsl::distinct(self.as_query())
    }
}

impl<Members, LateralScope, OrdinalityMode> crate::query_dsl::methods::LimitDsl
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Self: AsQuery,
    <Self as AsQuery>::Query: crate::query_dsl::methods::LimitDsl,
{
    type Output = <<Self as AsQuery>::Query as crate::query_dsl::methods::LimitDsl>::Output;
    fn limit(self, limit: i64) -> Self::Output {
        crate::query_dsl::methods::LimitDsl::limit(self.as_query(), limit)
    }
}

impl<Members, LateralScope, OrdinalityMode> crate::query_dsl::methods::OffsetDsl
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Self: AsQuery,
    <Self as AsQuery>::Query: crate::query_dsl::methods::OffsetDsl,
{
    type Output = <<Self as AsQuery>::Query as crate::query_dsl::methods::OffsetDsl>::Output;
    fn offset(self, offset: i64) -> Self::Output {
        crate::query_dsl::methods::OffsetDsl::offset(self.as_query(), offset)
    }
}

impl<'query, Members, LateralScope, OrdinalityMode, Database>
    crate::query_dsl::methods::BoxedDsl<'query, Database>
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Self: AsQuery,
    <Self as AsQuery>::Query: crate::query_dsl::methods::BoxedDsl<'query, Database>,
{
    type Output =
        <<Self as AsQuery>::Query as crate::query_dsl::methods::BoxedDsl<'query, Database>>::Output;
    fn internal_into_boxed(self) -> Self::Output {
        crate::query_dsl::methods::BoxedDsl::internal_into_boxed(self.as_query())
    }
}

impl<'query, Members, LateralScope, OrdinalityMode, Database>
    crate::query_dsl::methods::BoxedCloneDsl<'query, Database>
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Self: AsQuery,
    <Self as AsQuery>::Query: crate::query_dsl::methods::BoxedCloneDsl<'query, Database>,
{
    type Output = <<Self as AsQuery>::Query as crate::query_dsl::methods::BoxedCloneDsl<
        'query,
        Database,
    >>::Output;
    fn internal_into_boxed_clone(self) -> Self::Output {
        crate::query_dsl::methods::BoxedCloneDsl::internal_into_boxed_clone(self.as_query())
    }
}

pub(crate) mod private {
    use super::*;

    pub trait Members {
        type NamingRelation: TableFunctionRelation;
        type Arguments;
    }
    pub trait Selection<NamingRelation> {
        type Output: Expression;
        fn selection() -> Self::Output;
    }
    pub trait ColumnSelection<NamingRelation> {
        type Output: Expression;
        fn selection() -> Self::Output;
    }
    pub trait CountMembers<Relation> {
        type Count;
    }
    pub trait RenderMembers<Database: Backend> {
        fn walk_members<'query>(
            &'query self,
            out: AstPass<'_, 'query, Database>,
        ) -> QueryResult<()>;
        fn walk_names<'query>(&'query self, out: AstPass<'_, 'query, Database>) -> QueryResult<()>;
    }
    pub trait Member {
        type Relation: QueryRelation + TableFunctionRelation;
        type Arguments;
    }
    pub trait MemberMode {}
    impl MemberMode for BaseTypeColumnAlias {}
    impl MemberMode for ColumnDefinitions {}
    impl<Relation, Call> Member for FunctionCall<Relation, Call>
    where
        Relation: QueryRelation + TableFunctionRelation,
        Call: TableFunction,
        Call::ColumnAliases: MemberMode,
    {
        type Relation = Relation;
        type Arguments = Call;
    }

    pub trait RenderMember<Database: Backend>: Member {
        fn walk_member<'query>(&'query self, out: AstPass<'_, 'query, Database>)
        -> QueryResult<()>;
    }
    impl<Relation, Call, Database> RenderMember<Database> for FunctionCall<Relation, Call>
    where
        Database: Backend,
        Self: Member,
        Call: TableFunction + QueryFragment<Database>,
        Call::ColumnAliases: ColumnAliases<Relation>,
    {
        fn walk_member<'query>(
            &'query self,
            mut out: AstPass<'_, 'query, Database>,
        ) -> QueryResult<()> {
            self.call.walk_ast(out.reborrow())?;
            if Call::ColumnAliases::HAS_COLUMN_DEFINITIONS {
                out.push_sql(" AS ");
                Call::ColumnAliases::walk_ast(out.reborrow())?;
            }
            Ok(())
        }
    }
    pub trait ColumnNames {
        fn walk_names<Database: Backend>(out: AstPass<'_, '_, Database>) -> QueryResult<()>;
    }
    pub(crate) fn walk_name<Column, Database>(mut out: AstPass<'_, '_, Database>) -> QueryResult<()>
    where
        Database: Backend,
        Column: QueryRelationField,
        Column::QueryRelation: TableFunctionRelation,
    {
        let relation = Column::QueryRelation::name();
        let column = Column::NAME;
        let length = relation.len() + 1 + column.len();
        if length > 63 {
            return Err(Error::QueryBuilderError(
                alloc::format!("ROWS FROM column `{relation}.{column}` exceeds 63 bytes").into(),
            ));
        }
        let mut name = [0; 63];
        name[..relation.len()].copy_from_slice(relation.as_bytes());
        name[relation.len()] = b'.';
        name[relation.len() + 1..length].copy_from_slice(column.as_bytes());
        out.push_identifier(core::str::from_utf8(&name[..length]).expect("identifiers are UTF-8"))
    }

    impl<MembersTuple, Source> Members for AliasedMembers<MembersTuple, Source>
    where
        MembersTuple: Members,
        Source: AliasSource,
        Alias<Source>: TableFunctionRelation,
    {
        type NamingRelation = Alias<Source>;
        type Arguments = MembersTuple::Arguments;
    }
    impl<MembersTuple, Source, NamingRelation> Selection<NamingRelation>
        for AliasedMembers<MembersTuple, Source>
    where
        MembersTuple: Selection<NamingRelation>,
    {
        type Output = MembersTuple::Output;
        fn selection() -> Self::Output {
            MembersTuple::selection()
        }
    }
    impl<MembersTuple, Source, Relation> CountMembers<Relation> for AliasedMembers<MembersTuple, Source>
    where
        MembersTuple: CountMembers<Relation>,
    {
        type Count = MembersTuple::Count;
    }
    impl<MembersTuple, Source, Database> RenderMembers<Database>
        for AliasedMembers<MembersTuple, Source>
    where
        Database: Backend,
        MembersTuple: RenderMembers<Database>,
    {
        fn walk_members<'query>(
            &'query self,
            out: AstPass<'_, 'query, Database>,
        ) -> QueryResult<()> {
            self.members.walk_members(out)
        }
        fn walk_names<'query>(&'query self, out: AstPass<'_, 'query, Database>) -> QueryResult<()> {
            self.members.walk_names(out)
        }
    }
    impl<Relation> CountMembers<Relation> for () {
        type Count = Never;
    }

    macro_rules! tuple_impls {
        ($($size:tt { ($first_index:tt) -> $First:ident, $FirstSql:ident, $FirstOther:ident, $(($index:tt) -> $Member:ident, $SqlType:ident, $Other:ident,)* })+) => {$ (
            impl<NamingRelation, $First, $($Member,)*> ColumnSelection<NamingRelation> for ($First, $($Member,)*)
            where $First: QueryRelationField, $First::SqlType: IntoNullable<Nullable: crate::expression::TypedExpressionType>,
                $($Member: QueryRelationField, $Member::SqlType: IntoNullable<Nullable: crate::expression::TypedExpressionType>,)*
            {
                type Output = (RowsFromField<NamingRelation, $First>, $(RowsFromField<NamingRelation, $Member>,)*);
                fn selection() -> Self::Output { (RowsFromField::new(), $(RowsFromField::<NamingRelation, $Member>::new(),)*) }
            }
            impl<$First, $($Member,)*> ColumnNames for ($First, $($Member,)*)
            where $First: QueryRelationField, $First::QueryRelation: TableFunctionRelation,
                $($Member: QueryRelationField, $Member::QueryRelation: TableFunctionRelation,)*
            {
                fn walk_names<Database: Backend>(mut out: AstPass<'_, '_, Database>) -> QueryResult<()> {
                    walk_name::<$First, Database>(out.reborrow())?;
                    $(out.push_sql(", "); walk_name::<$Member, Database>(out.reborrow())?;)*
                    Ok(())
                }
            }
            impl<$First: Member, $($Member: Member,)*> Members for ($First, $($Member,)*) {
                type NamingRelation = $First::Relation;
                type Arguments = ($First::Arguments, $($Member::Arguments,)*);
            }
            impl<NamingRelation, $First, $($Member,)*> Selection<NamingRelation> for ($First, $($Member,)*)
            where $First: Member, <$First::Relation as QueryRelation>::AllColumns: ColumnSelection<NamingRelation>,
                $($Member: Member, <$Member::Relation as QueryRelation>::AllColumns: ColumnSelection<NamingRelation>,)*
            {
                type Output = (<<$First::Relation as QueryRelation>::AllColumns as ColumnSelection<NamingRelation>>::Output, $(<<$Member::Relation as QueryRelation>::AllColumns as ColumnSelection<NamingRelation>>::Output,)*);
                fn selection() -> Self::Output { (<<$First::Relation as QueryRelation>::AllColumns as ColumnSelection<NamingRelation>>::selection(), $(<<$Member::Relation as QueryRelation>::AllColumns as ColumnSelection<NamingRelation>>::selection(),)*) }
            }
            impl<Relation, $First, $($Member,)*> CountMembers<Relation> for ($First, $($Member,)*)
            where $First: Member, $First::Relation: AppearsInFromClause<Relation>, ($($Member,)*): CountMembers<Relation>,
                <$First::Relation as AppearsInFromClause<Relation>>::Count: Plus<<($($Member,)*) as CountMembers<Relation>>::Count>,
            { type Count = <<$First::Relation as AppearsInFromClause<Relation>>::Count as Plus<<($($Member,)*) as CountMembers<Relation>>::Count>>::Output; }
            impl<Database, $First, $($Member,)*> RenderMembers<Database> for ($First, $($Member,)*)
            where Database: Backend, $First: RenderMember<Database>, <$First::Relation as QueryRelation>::AllColumns: ColumnNames,
                $($Member: RenderMember<Database>, <$Member::Relation as QueryRelation>::AllColumns: ColumnNames,)*
            {
                fn walk_members<'query>(&'query self, mut out: AstPass<'_, 'query, Database>) -> QueryResult<()> {
                    self.$first_index.walk_member(out.reborrow())?;
                    $(out.push_sql(", "); self.$index.walk_member(out.reborrow())?;)*
                    Ok(())
                }
                fn walk_names<'query>(&'query self, mut out: AstPass<'_, 'query, Database>) -> QueryResult<()> {
                    <$First::Relation as QueryRelation>::AllColumns::walk_names(out.reborrow())?;
                    $(out.push_sql(", "); <$Member::Relation as QueryRelation>::AllColumns::walk_names(out.reborrow())?;)*
                    Ok(())
                }
            }
        )+};
    }
    crate::for_each_tuple!(tuple_impls);
}

impl<Members, OrdinalityMode> crate::query_dsl::lateral_join_dsl::private::LateralSource
    for RowsFrom<Members, NoFromClause, OrdinalityMode>
where
    Self: AsQuery,
{
    type Source = Self;
    type Query = <Self as AsQuery>::Query;
    fn into_query(self) -> Self::Query {
        self.as_query()
    }
}

impl<Left, Members, OrdinalityMode, Predicate, Kind>
    crate::query_dsl::lateral_join_dsl::InternalLateralJoinDsl<
        OnClauseWrapper<RowsFrom<Members, NoFromClause, OrdinalityMode>, Predicate>,
        Kind,
    > for Left
where
    Left: crate::query_dsl::lateral_join_dsl::private::LateralSource,
    Members: private::Members,
    Members::Arguments: AppearsOnTable<Left::Source>,
    Left::Query: InternalJoinDsl<RowsFrom<Members, Lateral, OrdinalityMode>, Kind, Predicate>,
{
    type Output = <Left::Query as InternalJoinDsl<
        RowsFrom<Members, Lateral, OrdinalityMode>,
        Kind,
        Predicate,
    >>::Output;
    fn join_lateral(
        self,
        right: OnClauseWrapper<RowsFrom<Members, NoFromClause, OrdinalityMode>, Predicate>,
        kind: Kind,
    ) -> Self::Output {
        self.into_query()
            .join(right.source.lateral(), kind, right.on)
    }
}

impl<Query, Members, OrdinalityMode, Source> crate::expression::subselect::ValidSubselect<Source>
    for crate::query_source::CorrelatedSelect<
        Query,
        RowsFrom<Members, NoFromClause, OrdinalityMode>,
    >
where
    Query: crate::expression::subselect::ValidSubselect<Source>
        + crate::query_dsl::lateral_join_dsl::private::LateralSource,
    Query::Source: QuerySource,
    Source: QuerySource,
    crate::query_source::joins::Join<Query::Source, Source, crate::query_source::joins::Inner>:
        crate::query_source::joins::ValidJoin,
    Members: private::Members,
    Members::Arguments: AppearsOnTable<Source>,
{
}

impl<Query, Members, OrdinalityMode, GroupBy>
    crate::expression::subselect::ValidSubselectGrouping<GroupBy>
    for crate::query_source::CorrelatedSelect<
        Query,
        RowsFrom<Members, NoFromClause, OrdinalityMode>,
    >
where
    Query: crate::expression::subselect::ValidSubselectGrouping<GroupBy>,
    Members: private::Members,
    Members::Arguments: ValidGrouping<GroupBy>,
    Query::IsAggregate: crate::expression::MixedAggregates<
            <Members::Arguments as ValidGrouping<GroupBy>>::IsAggregate,
        >,
{
    type IsAggregate = <Query::IsAggregate as crate::expression::MixedAggregates<
        <Members::Arguments as ValidGrouping<GroupBy>>::IsAggregate,
    >>::Output;
}

impl<Relation, Members, LateralScope, OrdinalityMode>
    SelectableExpression<RowsFrom<Members, LateralScope, OrdinalityMode>> for Ordinality<Relation>
where
    Self: AppearsOnTable<RowsFrom<Members, LateralScope, OrdinalityMode>>,
{
}

macro_rules! combine_rows {
    ($method:ident, $output:ident, $operator:ident, $duplicates:ident) => {
        fn $method<Right>(self, right: Right) -> crate::dsl::$output<Self, Right>
        where
            Right: AsQuery<
                SqlType = <<Self as AsQuery>::Query as crate::query_builder::Query>::SqlType,
            >,
        {
            crate::query_builder::combination_clause::CombinationClause::new(
                crate::query_builder::combination_clause::$operator,
                crate::query_builder::combination_clause::$duplicates,
                self.as_query(),
                right.as_query(),
            )
        }
    };
}

impl<Members, LateralScope, OrdinalityMode> crate::query_dsl::CombineDsl
    for RowsFrom<Members, LateralScope, OrdinalityMode>
where
    Self: AsQuery,
{
    type Query = <Self as AsQuery>::Query;
    combine_rows!(union, Union, Union, Distinct);
    combine_rows!(union_all, UnionAll, Union, All);
    combine_rows!(intersect, Intersect, Intersect, Distinct);
    combine_rows!(intersect_all, IntersectAll, Intersect, All);
    combine_rows!(except, Except, Except, Distinct);
    combine_rows!(except_all, ExceptAll, Except, All);
}
