use crate::query_builder::limit_clause::{LimitClause, NoLimitClause};
use crate::query_builder::limit_offset_clause::{
    BoxedCloneLimitOffsetClause, BoxedLimitOffsetClause, LimitOffsetClause,
};
use crate::query_builder::offset_clause::{NoOffsetClause, OffsetClause};
use crate::query_builder::{AstPass, IntoBoxedClause, IntoBoxedCloneClause, QueryFragment};
use crate::result::QueryResult;
use crate::sqlite::Sqlite;
use alloc::boxed::Box;
use alloc::sync::Arc;

impl QueryFragment<Sqlite> for LimitOffsetClause<NoLimitClause, NoOffsetClause> {
    fn walk_ast<'b>(&'b self, _out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        Ok(())
    }
}

impl<L> QueryFragment<Sqlite> for LimitOffsetClause<LimitClause<L>, NoOffsetClause>
where
    LimitClause<L>: QueryFragment<Sqlite>,
{
    fn walk_ast<'b>(&'b self, out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        self.limit_clause.walk_ast(out)?;
        Ok(())
    }
}

impl<O> QueryFragment<Sqlite> for LimitOffsetClause<NoLimitClause, OffsetClause<O>>
where
    OffsetClause<O>: QueryFragment<Sqlite>,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        // Sqlite requires a limit clause in front of any offset clause
        // using `LIMIT -1` is the same as not having any limit clause
        // https://sqlite.org/lang_select.html
        out.push_sql(" LIMIT -1 ");
        self.offset_clause.walk_ast(out)?;
        Ok(())
    }
}

impl<L, O> QueryFragment<Sqlite> for LimitOffsetClause<LimitClause<L>, OffsetClause<O>>
where
    LimitClause<L>: QueryFragment<Sqlite>,
    OffsetClause<O>: QueryFragment<Sqlite>,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        self.limit_clause.walk_ast(out.reborrow())?;
        self.offset_clause.walk_ast(out.reborrow())?;
        Ok(())
    }
}

/// Walk the limit and the offset of a boxed limit/offset clause, whichever pointer holds them.
fn walk_boxed_limit_offset<'b, P>(
    limit: Option<&'b P>,
    offset: Option<&'b P>,
    mut out: AstPass<'_, 'b, Sqlite>,
) -> QueryResult<()>
where
    P: QueryFragment<Sqlite>,
{
    match (limit, offset) {
        (Some(limit), Some(offset)) => {
            limit.walk_ast(out.reborrow())?;
            offset.walk_ast(out.reborrow())?;
        }
        (Some(limit), None) => {
            limit.walk_ast(out.reborrow())?;
        }
        (None, Some(offset)) => {
            // See the `QueryFragment` implementation for `LimitOffsetClause` for details.
            out.push_sql(" LIMIT -1 ");
            offset.walk_ast(out.reborrow())?;
        }
        (None, None) => {}
    }
    Ok(())
}

impl QueryFragment<Sqlite> for BoxedLimitOffsetClause<'_, Sqlite> {
    fn walk_ast<'b>(&'b self, out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        walk_boxed_limit_offset(self.limit.as_ref(), self.offset.as_ref(), out)
    }
}

impl QueryFragment<Sqlite> for BoxedCloneLimitOffsetClause<'_, Sqlite> {
    fn walk_ast<'b>(&'b self, out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        walk_boxed_limit_offset(self.limit.as_ref(), self.offset.as_ref(), out)
    }
}

// Have explicit impls here because we need to set `Some`/`None` for the clauses
// correspondingly, otherwise we cannot match on it in the `QueryFragment` impl
// above
impl<'a> IntoBoxedClause<'a, Sqlite> for LimitOffsetClause<NoLimitClause, NoOffsetClause> {
    type BoxedClause = BoxedLimitOffsetClause<'a, Sqlite>;

    fn into_boxed(self) -> Self::BoxedClause {
        BoxedLimitOffsetClause {
            limit: None,
            offset: None,
        }
    }
}

impl<'a, L> IntoBoxedClause<'a, Sqlite> for LimitOffsetClause<LimitClause<L>, NoOffsetClause>
where
    L: QueryFragment<Sqlite> + Send + 'a,
{
    type BoxedClause = BoxedLimitOffsetClause<'a, Sqlite>;

    fn into_boxed(self) -> Self::BoxedClause {
        BoxedLimitOffsetClause {
            limit: Some(Box::new(self.limit_clause)),
            offset: None,
        }
    }
}

impl<'a, O> IntoBoxedClause<'a, Sqlite> for LimitOffsetClause<NoLimitClause, OffsetClause<O>>
where
    O: QueryFragment<Sqlite> + Send + 'a,
{
    type BoxedClause = BoxedLimitOffsetClause<'a, Sqlite>;

    fn into_boxed(self) -> Self::BoxedClause {
        BoxedLimitOffsetClause {
            limit: None,
            offset: Some(Box::new(self.offset_clause)),
        }
    }
}

impl<'a, L, O> IntoBoxedClause<'a, Sqlite> for LimitOffsetClause<LimitClause<L>, OffsetClause<O>>
where
    L: QueryFragment<Sqlite> + Send + 'a,
    O: QueryFragment<Sqlite> + Send + 'a,
{
    type BoxedClause = BoxedLimitOffsetClause<'a, Sqlite>;

    fn into_boxed(self) -> Self::BoxedClause {
        BoxedLimitOffsetClause {
            limit: Some(Box::new(self.limit_clause)),
            offset: Some(Box::new(self.offset_clause)),
        }
    }
}

impl<'a, L> IntoBoxedClause<'a, Sqlite> for LimitClause<L>
where
    L: QueryFragment<Sqlite> + Send + 'a,
{
    type BoxedClause = Option<Box<dyn QueryFragment<Sqlite> + Send + 'a>>;

    fn into_boxed(self) -> Self::BoxedClause {
        Some(Box::new(self))
    }
}

impl<'a, O> IntoBoxedClause<'a, Sqlite> for OffsetClause<O>
where
    O: QueryFragment<Sqlite> + Send + 'a,
{
    type BoxedClause = Option<Box<dyn QueryFragment<Sqlite> + Send + 'a>>;

    fn into_boxed(self) -> Self::BoxedClause {
        Some(Box::new(self))
    }
}

impl<'a> IntoBoxedCloneClause<'a, Sqlite> for LimitOffsetClause<NoLimitClause, NoOffsetClause> {
    type BoxedCloneClause = BoxedCloneLimitOffsetClause<'a, Sqlite>;

    fn into_boxed_clone(self) -> Self::BoxedCloneClause {
        BoxedCloneLimitOffsetClause {
            limit: None,
            offset: None,
        }
    }
}

impl<'a, L> IntoBoxedCloneClause<'a, Sqlite> for LimitOffsetClause<LimitClause<L>, NoOffsetClause>
where
    L: QueryFragment<Sqlite> + Send + Sync + 'a,
{
    type BoxedCloneClause = BoxedCloneLimitOffsetClause<'a, Sqlite>;

    fn into_boxed_clone(self) -> Self::BoxedCloneClause {
        BoxedCloneLimitOffsetClause {
            limit: Some(Arc::new(self.limit_clause)),
            offset: None,
        }
    }
}

impl<'a, O> IntoBoxedCloneClause<'a, Sqlite> for LimitOffsetClause<NoLimitClause, OffsetClause<O>>
where
    O: QueryFragment<Sqlite> + Send + Sync + 'a,
{
    type BoxedCloneClause = BoxedCloneLimitOffsetClause<'a, Sqlite>;

    fn into_boxed_clone(self) -> Self::BoxedCloneClause {
        BoxedCloneLimitOffsetClause {
            limit: None,
            offset: Some(Arc::new(self.offset_clause)),
        }
    }
}

impl<'a, L, O> IntoBoxedCloneClause<'a, Sqlite>
    for LimitOffsetClause<LimitClause<L>, OffsetClause<O>>
where
    L: QueryFragment<Sqlite> + Send + Sync + 'a,
    O: QueryFragment<Sqlite> + Send + Sync + 'a,
{
    type BoxedCloneClause = BoxedCloneLimitOffsetClause<'a, Sqlite>;

    fn into_boxed_clone(self) -> Self::BoxedCloneClause {
        BoxedCloneLimitOffsetClause {
            limit: Some(Arc::new(self.limit_clause)),
            offset: Some(Arc::new(self.offset_clause)),
        }
    }
}

impl<'a, L> IntoBoxedCloneClause<'a, Sqlite> for LimitClause<L>
where
    L: QueryFragment<Sqlite> + Send + Sync + 'a,
{
    type BoxedCloneClause = Option<Arc<dyn QueryFragment<Sqlite> + Send + Sync + 'a>>;

    fn into_boxed_clone(self) -> Self::BoxedCloneClause {
        Some(Arc::new(self))
    }
}

impl<'a, O> IntoBoxedCloneClause<'a, Sqlite> for OffsetClause<O>
where
    O: QueryFragment<Sqlite> + Send + Sync + 'a,
{
    type BoxedCloneClause = Option<Arc<dyn QueryFragment<Sqlite> + Send + Sync + 'a>>;

    fn into_boxed_clone(self) -> Self::BoxedCloneClause {
        Some(Arc::new(self))
    }
}
