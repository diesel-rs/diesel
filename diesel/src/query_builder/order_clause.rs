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

/// A boxed variant of [`OrderClause`]
///
/// This type is only relevant for implementing custom backends
#[allow(missing_debug_implementations)]
#[derive(Clone)]
#[cfg_attr(
    diesel_docsrs,
    doc(cfg(feature = "i-implement-a-third-party-backend-and-opt-into-breaking-changes"))
)]
pub enum BoxedOrderClause<T> {
    /// No `ORDER BY` clause is set
    None,
    /// A single `ORDER BY` clause is set
    Single(T),
    /// Multiple `ORDER BY` clauses are set
    Multiple(Vec<T>),
}

impl<T> BoxedOrderClause<T> {
    pub(crate) fn push(&mut self, order: T) {
        match core::mem::replace(self, Self::None) {
            Self::None => *self = Self::Single(order),
            Self::Single(existing) => *self = Self::Multiple(vec![existing, order]),
            Self::Multiple(mut clauses) => {
                clauses.push(order);
                *self = Self::Multiple(clauses);
            }
        }
    }
}

impl<DB, T> QueryFragment<DB> for BoxedOrderClause<T>
where
    DB: Backend,
    T: QueryFragment<DB>,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        let mut clauses = match self {
            Self::None => return Ok(()),
            Self::Single(clause) => core::slice::from_ref(clause),
            Self::Multiple(clauses) => clauses.as_slice(),
        }
        .iter();

        let first = loop {
            match clauses.next() {
                Some(clause) if clause.is_noop(out.backend())? => continue,
                Some(clause) => break clause,
                None => return Ok(()),
            }
        };

        out.push_sql(" ORDER BY ");
        first.walk_ast(out.reborrow())?;
        for clause in clauses {
            if !clause.is_noop(out.backend())? {
                out.push_sql(", ");
                clause.walk_ast(out.reborrow())?;
            }
        }
        Ok(())
    }
}

impl<T> QueryId for BoxedOrderClause<T> {
    type QueryId = ();

    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<T> From<NoOrderClause> for BoxedOrderClause<T> {
    fn from(_: NoOrderClause) -> Self {
        Self::None
    }
}

impl<'a, DB, Expr> From<OrderClause<Expr>>
    for BoxedOrderClause<Box<dyn QueryFragment<DB> + Send + 'a>>
where
    DB: Backend,
    Expr: QueryFragment<DB> + Send + 'a,
{
    fn from(order: OrderClause<Expr>) -> Self {
        Self::Single(Box::new(order.0))
    }
}

impl<'a, DB, Expr> From<OrderClause<Expr>>
    for BoxedOrderClause<Arc<dyn QueryFragment<DB> + Send + Sync + 'a>>
where
    DB: Backend,
    Expr: QueryFragment<DB> + Send + Sync + 'a,
{
    fn from(order: OrderClause<Expr>) -> Self {
        Self::Single(Arc::new(order.0))
    }
}

impl<GB> ValidGrouping<GB> for NoOrderClause {
    type IsAggregate = is_aggregate::Never;
}

impl<GB, Expr: ValidGrouping<GB>> ValidGrouping<GB> for OrderClause<Expr> {
    type IsAggregate = Expr::IsAggregate;
}
