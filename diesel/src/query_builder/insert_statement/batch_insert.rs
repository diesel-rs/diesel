use super::ValuesClause;
use crate::QueryResult;
use crate::backend::{Backend, SqlDialect, sql_dialect};
use crate::insertable::CanInsertInSingleQuery;
use crate::query_builder::{AstPass, QueryFragment, QueryId};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::marker::PhantomData;

/// This type represents a batch insert clause, which allows
/// to insert multiple rows at once.
///
/// Custom backends can specialize the [`QueryFragment`]
/// implementation via [`SqlDialect::BatchInsertSupport`]
/// or provide fully custom [`ExecuteDsl`](crate::query_dsl::methods::ExecuteDsl)
/// and [`LoadQuery`](crate::query_dsl::methods::LoadQuery) implementations
#[cfg_attr(
    feature = "i-implement-a-third-party-backend-and-opt-into-breaking-changes",
    cfg(feature = "i-implement-a-third-party-backend-and-opt-into-breaking-changes")
)]
#[derive(Debug)]
pub struct BatchInsert<V, Tab, QId, const STABLE_QUERY_ID: bool> {
    /// List of values that should be inserted
    pub values: V,
    _marker: PhantomData<(QId, Tab)>,
}

impl<V, Tab, QId, const STABLE_QUERY_ID: bool> BatchInsert<V, Tab, QId, STABLE_QUERY_ID> {
    pub(crate) fn new(values: V) -> Self {
        Self {
            values,
            _marker: PhantomData,
        }
    }
}

impl<V, QId: 'static, Tab: 'static, const STABLE_QUERY_ID: bool> QueryId
    for BatchInsert<Vec<V>, Tab, QId, STABLE_QUERY_ID>
where
    V: QueryId,
{
    type QueryId = QId;

    const HAS_STATIC_QUERY_ID: bool = STABLE_QUERY_ID && V::HAS_STATIC_QUERY_ID;
}

impl<T, Table, QId, DB, const HAS_STATIC_QUERY_ID: bool> CanInsertInSingleQuery<DB>
    for BatchInsert<T, Table, QId, HAS_STATIC_QUERY_ID>
where
    T: CanInsertInSingleQuery<DB>,
    DB: Backend,
    DB: SqlDialect<
        InsertWithDefaultKeyword = sql_dialect::default_keyword_for_insert::IsoSqlDefaultKeyword,
    >,
{
    fn rows_to_insert(&self) -> Option<usize> {
        self.values.rows_to_insert()
    }
}

impl<T, DB, const N: usize> CanInsertInSingleQuery<DB> for [T; N]
where
DB: Backend+ SqlDialect<InsertWithDefaultKeyword = sql_dialect::default_keyword_for_insert::IsoSqlDefaultKeyword>
{
    fn rows_to_insert(&self) -> Option<usize> {
        Some(N)
    }
}

impl<T, DB, const N: usize> CanInsertInSingleQuery<DB> for Box<[T; N]>
where
    DB: Backend+ SqlDialect<InsertWithDefaultKeyword = sql_dialect::default_keyword_for_insert::IsoSqlDefaultKeyword>
{
    fn rows_to_insert(&self) -> Option<usize> {
        Some(N)
    }
}

impl<T, DB, const N: usize> CanInsertInSingleQuery<DB> for alloc::rc::Rc<[T; N]>
where
    DB: Backend+ SqlDialect<InsertWithDefaultKeyword = sql_dialect::default_keyword_for_insert::IsoSqlDefaultKeyword>
{
    fn rows_to_insert(&self) -> Option<usize> {
        Some(N)
    }
}

impl<T, DB, const N: usize> CanInsertInSingleQuery<DB> for alloc::sync::Arc<[T; N]>
where
    DB: Backend+ SqlDialect<InsertWithDefaultKeyword = sql_dialect::default_keyword_for_insert::IsoSqlDefaultKeyword>
{
    fn rows_to_insert(&self) -> Option<usize> {
        Some(N)
    }
}

impl<T, DB> CanInsertInSingleQuery<DB> for [T]
where
    DB: Backend+ SqlDialect<InsertWithDefaultKeyword = sql_dialect::default_keyword_for_insert::IsoSqlDefaultKeyword>
{
    fn rows_to_insert(&self) -> Option<usize> {
        Some(self.len())
    }
}

impl<T, DB> CanInsertInSingleQuery<DB> for Vec<T>
where
    DB: Backend+ SqlDialect<InsertWithDefaultKeyword = sql_dialect::default_keyword_for_insert::IsoSqlDefaultKeyword>,
{
    fn rows_to_insert(&self) -> Option<usize> {
        Some(self.len())
    }
}

impl<Tab, DB, V, QId, const HAS_STATIC_QUERY_ID: bool> QueryFragment<DB>
    for BatchInsert<V, Tab, QId, HAS_STATIC_QUERY_ID>
where
    DB: Backend,
    Self: QueryFragment<DB, DB::BatchInsertSupport>,
{
    fn walk_ast<'b>(&'b self, pass: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        <Self as QueryFragment<DB, DB::BatchInsertSupport>>::walk_ast(self, pass)
    }
}

impl<Tab, DB, V, QId, const HAS_STATIC_QUERY_ID: bool>
    QueryFragment<DB, sql_dialect::batch_insert_support::PostgresLikeBatchInsertSupport>
    for BatchInsert<Vec<ValuesClause<V, Tab>>, Tab, QId, HAS_STATIC_QUERY_ID>
where
    DB: Backend
        + SqlDialect<
            BatchInsertSupport = sql_dialect::batch_insert_support::PostgresLikeBatchInsertSupport,
        >,
    DB::InsertWithDefaultKeyword: sql_dialect::default_keyword_for_insert::SupportsDefaultKeyword,
    ValuesClause<V, Tab>: QueryFragment<DB>,
    V: QueryFragment<DB>,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        if !HAS_STATIC_QUERY_ID {
            out.unsafe_to_cache_prepared();
        }

        let mut values = self.values.iter();
        if let Some(value) = values.next() {
            value.walk_ast(out.reborrow())?;
        }
        for value in values {
            out.push_sql(", (");
            value.values.walk_ast(out.reborrow())?;
            out.push_sql(")");
        }
        Ok(())
    }
}

/// A batch insert whose values are known to contain no defaultable
/// (default-valued) columns, wrapped so it can go through the
/// single-statement path on SQLite.
///
/// `BatchInsert` itself cannot carry the SQLite single-statement
/// capability: giving it `QueryFragment<Sqlite, SqliteBatchInsert>` /
/// `CanInsertInSingleQuery<Sqlite>` would let the blanket
/// `ExecuteDsl` (load_dsl.rs:91) serve `Yes` (defaults) batches too,
/// and the SQLite dispatch that splits those per-row would then
/// overlap the blanket (E0119, diesel #5403). By putting the
/// capability on this distinct wrapper type instead, only batches
/// wrapped here — i.e. only `No` batches, wrapped at construction
/// in `Insertable::values` — take the single-statement path; the
/// `Yes` case keeps the plain `BatchInsert` and the dispatch.
/// For other backends the wrapper forwards to the inner
/// `BatchInsert`, so their paths are unchanged.
#[derive(Debug)]
pub struct SingleQueryBatch<V, Tab, QId, const STABLE_QUERY_ID: bool>(
    pub(crate) BatchInsert<V, Tab, QId, STABLE_QUERY_ID>,
);

impl<V, Tab, QId, const STABLE_QUERY_ID: bool> SingleQueryBatch<V, Tab, QId, STABLE_QUERY_ID> {
    pub(crate) fn new(values: BatchInsert<V, Tab, QId, STABLE_QUERY_ID>) -> Self {
        Self(values)
    }
}

impl<V, Tab, QId, const STABLE_QUERY_ID: bool> QueryId
    for SingleQueryBatch<V, Tab, QId, STABLE_QUERY_ID>
where
    BatchInsert<V, Tab, QId, STABLE_QUERY_ID>: QueryId,
{
    type QueryId = <BatchInsert<V, Tab, QId, STABLE_QUERY_ID> as QueryId>::QueryId;

    const HAS_STATIC_QUERY_ID: bool =
        <BatchInsert<V, Tab, QId, STABLE_QUERY_ID> as QueryId>::HAS_STATIC_QUERY_ID;
}

// The specialized two-parameter fragment for the wrapper: the
// single-statement multi-row VALUES walk, kept verbatim from the
// corrected fix (only the self-type moved from `BatchInsert` here).
#[cfg(feature = "__sqlite-shared")]
impl<V, Tab, QId, const HAS_STATIC_QUERY_ID: bool>
    QueryFragment<crate::sqlite::Sqlite, crate::sqlite::backend::SqliteBatchInsert>
    for SingleQueryBatch<Vec<ValuesClause<V, Tab>>, Tab, QId, HAS_STATIC_QUERY_ID>
where
    ValuesClause<V, Tab>: QueryFragment<crate::sqlite::Sqlite>,
    V: QueryFragment<crate::sqlite::Sqlite>,
{
    fn walk_ast<'b>(
        &'b self,
        mut out: AstPass<'_, 'b, crate::sqlite::Sqlite>,
    ) -> QueryResult<()> {
        if !HAS_STATIC_QUERY_ID {
            out.unsafe_to_cache_prepared();
        }
        let mut values = self.0.values.iter();
        if let Some(value) = values.next() {
            value.walk_ast(out.reborrow())?;
        }
        for value in values {
            out.push_sql(", (");
            value.values.walk_ast(out.reborrow())?;
            out.push_sql(")");
        }
        Ok(())
    }
}

// The plain `QueryFragment<Sqlite>` for the wrapper, delegating to
// the specialized fragment above (same pattern as `BatchInsert`'s
// own delegation). Gated on the same feature so it only exists
// when the specialized fragment does.
#[cfg(feature = "__sqlite-shared")]
impl<V, Tab, QId, const HAS_STATIC_QUERY_ID: bool> QueryFragment<crate::sqlite::Sqlite>
    for SingleQueryBatch<Vec<ValuesClause<V, Tab>>, Tab, QId, HAS_STATIC_QUERY_ID>
where
    Self: QueryFragment<crate::sqlite::Sqlite, crate::sqlite::backend::SqliteBatchInsert>,
{
    fn walk_ast<'b>(&'b self, pass: AstPass<'_, 'b, crate::sqlite::Sqlite>) -> QueryResult<()> {
        <Self as QueryFragment<
            crate::sqlite::Sqlite,
            crate::sqlite::backend::SqliteBatchInsert,
        >>::walk_ast(self, pass)
    }
}

// `CanInsertInSingleQuery<Sqlite>` for the wrapper, gated on the
// same internal helper as `SqliteBatchInsertWrapper` so the
// capability stays scoped to this wrapper type and does not leak
// onto plain `BatchInsert`.
#[cfg(feature = "__sqlite-shared")]
impl<V, T, QId, const STATIC_QUERY_ID: bool> CanInsertInSingleQuery<crate::sqlite::Sqlite>
    for SingleQueryBatch<Vec<ValuesClause<V, T>>, T, QId, STATIC_QUERY_ID>
where
    super::insert_with_default_for_sqlite::SqliteCanInsertInSingleQueryHelper<V>:
        CanInsertInSingleQuery<crate::sqlite::Sqlite>,
{
    fn rows_to_insert(&self) -> Option<usize> {
        Some(self.0.values.len())
    }
}

// For every other backend the wrapper forwards to the inner
// `BatchInsert`, so Postgres/MySQL (and custom backends) keep
// their existing paths unchanged. (There is deliberately no
// separate generic `QueryFragment<DB, DB::BatchInsertSupport>`
// delegation here: `QueryFragment`'s support parameter defaults,
// so that impl would overlap this one — the inner `BatchInsert`
// already carries the support-specific fragment.)
//
// The generic impls below coexist with the SQLite-specific impls
// above only because the inner `BatchInsert` does *not* implement
// the SQLite fragments: for `DB = Sqlite` the generic impl's
// where-clause needs `BatchInsert: QueryFragment<Sqlite>`, which
// would require `BatchInsert: QueryFragment<Sqlite,
// SqliteBatchInsert>` — an impl that does not exist (that absence
// is the #5403 bug itself). Landing such an impl for plain
// `BatchInsert` would make these generic impls overlap it (E0119);
// the same holds for `CanInsertInSingleQuery` below (the inner
// `BatchInsert` requires `InsertWithDefaultKeyword =
// IsoSqlDefaultKeyword`, which SQLite does not satisfy).
impl<Tab, DB, V, QId, const HAS_STATIC_QUERY_ID: bool> QueryFragment<DB>
    for SingleQueryBatch<V, Tab, QId, HAS_STATIC_QUERY_ID>
where
    DB: Backend,
    BatchInsert<V, Tab, QId, HAS_STATIC_QUERY_ID>: QueryFragment<DB>,
{
    fn walk_ast<'b>(&'b self, pass: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        self.0.walk_ast(pass)
    }
}

// Same coherence note as above: this only compiles because the inner
// `BatchInsert` does not implement `CanInsertInSingleQuery<Sqlite>`.
impl<T, Tab, QId, DB, const HAS_STATIC_QUERY_ID: bool> CanInsertInSingleQuery<DB>
    for SingleQueryBatch<T, Tab, QId, HAS_STATIC_QUERY_ID>
where
    DB: Backend,
    BatchInsert<T, Tab, QId, HAS_STATIC_QUERY_ID>: CanInsertInSingleQuery<DB>,
{
    fn rows_to_insert(&self) -> Option<usize> {
        self.0.rows_to_insert()
    }
}
