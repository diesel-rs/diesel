use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use crate::expression::{ValidGrouping, is_aggregate};

simple_clause!(
    /// DSL node that represents that no order clause is set
    NoOrderClause,
    /// DSL node that represents that an order clause is set
    OrderClause,
    " ORDER BY "
);

fn walk_boxed_order_clauses<'b, DB, T>(
    clauses: &'b [T],
    mut out: AstPass<'_, 'b, DB>,
) -> QueryResult<()>
where
    DB: Backend,
    T: QueryFragment<DB>,
{
    let mut needs_comma = false;
    for clause in clauses {
        if !clause.is_noop(out.backend())? {
            if needs_comma {
                out.push_sql(", ");
            } else {
                out.push_sql(" ORDER BY ");
            }
            clause.walk_ast(out.reborrow())?;
            needs_comma = true;
        }
    }
    Ok(())
}

/// A boxed variant of [`OrderClause`]
///
/// This type is only relevant for implementing custom backends
#[allow(missing_debug_implementations)]
#[cfg_attr(
    diesel_docsrs,
    doc(cfg(feature = "i-implement-a-third-party-backend-and-opt-into-breaking-changes"))
)]
pub struct BoxedOrderClause<'a, DB> {
    clauses: Vec<Box<dyn QueryFragment<DB> + Send + 'a>>,
}

impl<'a, DB> BoxedOrderClause<'a, DB> {
    pub(crate) fn push<Expr>(&mut self, order: Expr)
    where
        DB: Backend,
        Expr: QueryFragment<DB> + Send + 'a,
    {
        self.clauses.push(Box::new(order));
    }
}

impl<DB> QueryFragment<DB> for BoxedOrderClause<'_, DB>
where
    DB: Backend,
{
    fn walk_ast<'b>(&'b self, out: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        walk_boxed_order_clauses(&self.clauses, out)
    }
}

impl<DB> QueryId for BoxedOrderClause<'_, DB> {
    type QueryId = ();

    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<'a, DB, Expr> From<OrderClause<Expr>> for BoxedOrderClause<'a, DB>
where
    DB: Backend,
    Expr: QueryFragment<DB> + Send + 'a,
{
    fn from(order: OrderClause<Expr>) -> Self {
        Self {
            clauses: vec![Box::new(order.0)],
        }
    }
}

impl<DB> From<NoOrderClause> for BoxedOrderClause<'_, DB>
where
    DB: Backend,
{
    fn from(_: NoOrderClause) -> Self {
        Self {
            clauses: Vec::new(),
        }
    }
}

/// A cloneable boxed variant of [`OrderClause`]
///
/// This type is only relevant for implementing custom backends
#[allow(missing_debug_implementations)]
#[cfg_attr(
    diesel_docsrs,
    doc(cfg(feature = "i-implement-a-third-party-backend-and-opt-into-breaking-changes"))
)]
pub struct BoxedCloneOrderClause<'a, DB> {
    clauses: Vec<Arc<dyn QueryFragment<DB> + Send + Sync + 'a>>,
}

impl<DB> Clone for BoxedCloneOrderClause<'_, DB> {
    fn clone(&self) -> Self {
        Self {
            clauses: self.clauses.iter().map(Arc::clone).collect(),
        }
    }
}

impl<'a, DB> BoxedCloneOrderClause<'a, DB> {
    pub(crate) fn push<Expr>(&mut self, order: Expr)
    where
        DB: Backend,
        Expr: QueryFragment<DB> + Send + Sync + 'a,
    {
        self.clauses.push(Arc::new(order));
    }
}

impl<DB> QueryFragment<DB> for BoxedCloneOrderClause<'_, DB>
where
    DB: Backend,
{
    fn walk_ast<'b>(&'b self, out: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        walk_boxed_order_clauses(&self.clauses, out)
    }
}

impl<DB> QueryId for BoxedCloneOrderClause<'_, DB> {
    type QueryId = ();

    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<'a, DB, Expr> From<OrderClause<Expr>> for BoxedCloneOrderClause<'a, DB>
where
    DB: Backend,
    Expr: QueryFragment<DB> + Send + Sync + 'a,
{
    fn from(order: OrderClause<Expr>) -> Self {
        Self {
            clauses: vec![Arc::new(order.0)],
        }
    }
}

impl<DB> From<NoOrderClause> for BoxedCloneOrderClause<'_, DB>
where
    DB: Backend,
{
    fn from(_: NoOrderClause) -> Self {
        Self {
            clauses: Vec::new(),
        }
    }
}

impl<GB> ValidGrouping<GB> for NoOrderClause {
    type IsAggregate = is_aggregate::Never;
}

impl<GB, Expr: ValidGrouping<GB>> ValidGrouping<GB> for OrderClause<Expr> {
    type IsAggregate = Expr::IsAggregate;
}
