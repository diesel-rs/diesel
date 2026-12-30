use super::AggregateExpression;
use super::IsAggregateFunction;
use super::NoWindow;
use super::aggregate_order::NoOrder;
use super::over_clause::ValidAggregateFilterForWindow;
use super::prefix::NoPrefix;
use crate::Expression;
use crate::QueryResult;
use crate::backend::{Backend, SqlDialect, sql_dialect};
use crate::expression::NonAggregate;
use crate::query_builder::QueryFragment;
use crate::query_builder::where_clause::NoWhereClause;
use crate::query_builder::where_clause::WhereAnd;
use crate::query_builder::{AstPass, QueryId};
use crate::sql_types::BoolOrNullableBool;

empty_clause!(NoFilter);

#[derive(QueryId, Copy, Clone, Debug)]
pub struct Filter<P>(P);

impl<P, DB> QueryFragment<DB> for Filter<P>
where
    Self: QueryFragment<DB, DB::AggregateFunctionExpressions>,
    DB: Backend,
{
    fn walk_ast<'b>(&'b self, pass: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        <Self as QueryFragment<DB, DB::AggregateFunctionExpressions>>::walk_ast(self, pass)
    }
}

impl<P, DB>
    QueryFragment<
        DB,
        sql_dialect::aggregate_function_expressions::PostgresLikeAggregateFunctionExpressions,
    > for Filter<P>
where
    P: QueryFragment<DB>,
    DB: Backend + SqlDialect<AggregateFunctionExpressions = sql_dialect::aggregate_function_expressions::PostgresLikeAggregateFunctionExpressions>,
{
    fn walk_ast<'b>(&'b self, mut pass: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        pass.push_sql(" FILTER (");
        self.0.walk_ast(pass.reborrow())?;
        pass.push_sql(")");
        Ok(())
    }
}

pub trait FilterDsl<P> {
    type Output;

    fn filter(self, f: P) -> Self::Output;
}

impl<P, T, ST> FilterDsl<P> for T
where
    T: IsAggregateFunction,
    P: Expression<SqlType = ST> + NonAggregate,
    ST: BoolOrNullableBool,
{
    type Output =
        AggregateExpression<T, NoPrefix, NoOrder, Filter<<NoWhereClause as WhereAnd<P>>::Output>>;

    fn filter(self, f: P) -> Self::Output {
        AggregateExpression {
            prefix: NoPrefix,
            function: self,
            order: NoOrder,
            filter: Filter(NoWhereClause.and(f)),
            window: NoWindow,
        }
    }
}

impl<Fn, P, Prefix, Order, F, Window, ST> FilterDsl<P>
    for AggregateExpression<Fn, Prefix, Order, Filter<F>, Window>
where
    P: Expression<SqlType = ST> + NonAggregate,
    ST: BoolOrNullableBool,
    F: WhereAnd<P>,
    Filter<<F as WhereAnd<P>>::Output>: ValidAggregateFilterForWindow<Fn, Window>,
{
    type Output =
        AggregateExpression<Fn, Prefix, Order, Filter<<F as WhereAnd<P>>::Output>, Window>;

    fn filter(self, f: P) -> Self::Output {
        AggregateExpression {
            prefix: self.prefix,
            function: self.function,
            order: self.order,
            filter: Filter(WhereAnd::<P>::and(self.filter.0, f)),
            window: self.window,
        }
    }
}

impl<Fn, P, Prefix, Order, Window, ST> FilterDsl<P>
    for AggregateExpression<Fn, Prefix, Order, NoFilter, Window>
where
    P: Expression<SqlType = ST> + NonAggregate,
    ST: BoolOrNullableBool,
    NoWhereClause: WhereAnd<P>,
    Filter<<NoWhereClause as WhereAnd<P>>::Output>: ValidAggregateFilterForWindow<Fn, Window>,
{
    type Output = AggregateExpression<
        Fn,
        Prefix,
        Order,
        Filter<<NoWhereClause as WhereAnd<P>>::Output>,
        Window,
    >;

    fn filter(self, f: P) -> Self::Output {
        AggregateExpression {
            prefix: self.prefix,
            function: self.function,
            order: self.order,
            filter: Filter(WhereAnd::<P>::and(NoWhereClause, f)),
            window: self.window,
        }
    }
}
