#[doc(hidden)]
pub mod insertable {
    #[doc(hidden)]
    pub use crate::query_builder::insert_statement::UndecoratedInsertRecord;

    // Type aliases, not re-exports: a re-export would change the path rustc prints for
    // these types in error messages.
    use crate::insertable::{ColumnInsertValue, DefaultableColumnInsertValue};
    use crate::query_builder::insert_statement::ValuesClause;
    #[doc(hidden)]
    pub type Values<T, Tab> = ValuesClause<T, Tab>;
    #[doc(hidden)]
    pub type ColumnValue<Col, T> = ColumnInsertValue<Col, AsExpr<T, Col>>;
    #[doc(hidden)]
    pub type DefaultableColumnValue<Col, T> = DefaultableColumnInsertValue<ColumnValue<Col, T>>;

    use crate::expression::{AsExpression, Expression};
    use crate::helper_types::AsExpr;
    use crate::query_source::Column;
    use crate::sql_types::SqlType;

    #[doc(hidden)]
    pub fn values_clause<T, Tab>(values: T) -> Values<T, Tab> {
        ValuesClause::new(values)
    }

    pub fn column_value<Col, T>(value: T) -> ColumnValue<Col, T>
    where
        Col: Column,
        <Col as Expression>::SqlType: SqlType,
        T: AsExpression<<Col as Expression>::SqlType>,
    {
        ColumnInsertValue::new(value.as_expression())
    }

    #[doc(hidden)]
    pub fn defaultable_column_value<Col, T>(value: Option<T>) -> DefaultableColumnValue<Col, T>
    where
        Col: Column,
        <Col as Expression>::SqlType: SqlType,
        T: AsExpression<<Col as Expression>::SqlType>,
    {
        match value {
            Some(v) => DefaultableColumnInsertValue::Expression(column_value::<Col, T>(v)),
            None => DefaultableColumnInsertValue::Default,
        }
    }
}

#[doc(hidden)]
pub mod as_expression {
    #[doc(hidden)]
    pub use crate::expression::bound::Bound;
}

#[doc(hidden)]
pub mod as_changeset {
    // Type alias, not a re-export: see `insertable`
    use crate::query_builder::update_statement::changeset::{Assign, ColumnWrapperForUpdate};
    #[doc(hidden)]
    pub type ColumnAssign<Col, T> = Assign<ColumnWrapperForUpdate<Col>, AsExpr<T, Col>>;

    use crate::expression::{AppearsOnTable, AsExpression, Expression};
    use crate::helper_types::AsExpr;
    use crate::query_source::Column;
    use crate::sql_types::SqlType;

    #[doc(hidden)]
    pub fn assign<Col, T>(column: Col, value: T) -> ColumnAssign<Col, T>
    where
        Col: Column,
        <Col as Expression>::SqlType: SqlType,
        T: AsExpression<<Col as Expression>::SqlType>,
        AsExpr<T, Col>: AppearsOnTable<<Col as Column>::Table>,
    {
        Assign {
            target: ColumnWrapperForUpdate(column),
            expr: value.as_expression(),
        }
    }
}

#[doc(hidden)]
pub mod numeric_ops {
    #[doc(hidden)]
    pub use crate::expression::ops::numeric::*;
}

#[doc(hidden)]
pub mod multiconnection {
    #[doc(hidden)]
    pub use crate::connection::private::{ConnectionSealed, MultiConnectionHelper};
    #[doc(hidden)]
    pub use crate::expression::operators::Concat;
    #[doc(hidden)]
    pub use crate::query_builder::ast_pass::AstPassHelper;
    #[doc(hidden)]
    pub use crate::query_builder::insert_statement::DefaultValues;
    #[doc(hidden)]
    pub use crate::query_builder::insert_statement::InsertStatement;
    #[doc(hidden)]
    pub use crate::query_builder::limit_offset_clause::{
        BoxedCloneLimitOffsetClause, BoxedLimitOffsetClause, LimitOffsetClause,
    };
    #[doc(hidden)]
    pub use crate::query_builder::returning::ReturningClause;
    #[doc(hidden)]
    pub use crate::query_builder::select_statement::SelectStatement;
    #[doc(hidden)]
    pub use crate::query_builder::select_statement::boxed::BoxedSelectStatement;
    #[doc(hidden)]
    pub use crate::query_builder::select_statement::boxed_clone::{
        BoxedCloneQueryHelper, BoxedCloneSelectStatement,
    };
    #[doc(hidden)]
    pub use crate::query_builder::update_statement::UpdateStatement;
    #[doc(hidden)]
    pub use crate::row::private::RowSealed;
    #[doc(hidden)]
    pub mod sql_dialect {
        #[doc(hidden)]
        pub use crate::backend::sql_dialect::*;
    }
    #[doc(hidden)]
    pub use crate::backend::private::{DieselReserveSpecialization, TrustedBackend};
    #[doc(hidden)]
    pub mod array_comparison {
        #[doc(hidden)]
        pub use crate::expression::array_comparison::*;
    }
    #[doc(hidden)]
    pub use crate::expression::exists::Exists;
    #[doc(hidden)]
    pub use crate::query_builder::from_clause::NoFromClause;
    #[doc(hidden)]
    pub use crate::query_builder::insert_statement::batch_insert::BatchInsert;
    #[doc(hidden)]
    pub use crate::row::private::PartialRow;

    #[doc(hidden)]
    pub use crate::query_builder::update_statement::batch_update::BatchUpdate;

    #[doc(hidden)]
    pub use crate::query_builder::limit_clause::{LimitClause, NoLimitClause};
    #[doc(hidden)]
    pub use crate::query_builder::offset_clause::{NoOffsetClause, OffsetClause};

    #[doc(hidden)]
    pub use crate::query_builder::select_statement::boxed::BoxedQueryHelper;

    #[doc(hidden)]
    pub use crate::query_builder::select_statement::SelectStatementAccessor;

    #[doc(hidden)]
    pub use crate::query_builder::insert_statement::InsertStatementAccessor;

    #[doc(hidden)]
    pub use crate::query_builder::update_statement::UpdateStatementAccessor;

    #[doc(hidden)]
    #[cfg(feature = "chrono")]
    pub use chrono;

    #[doc(hidden)]
    #[cfg(feature = "time")]
    pub use time;

    #[doc(hidden)]
    #[cfg(feature = "jiff")]
    pub use jiff;

    #[doc(hidden)]
    #[cfg(feature = "numeric")]
    pub use bigdecimal;

    #[doc(hidden)]
    #[macro_export]
    #[cfg(feature = "r2d2")]
    macro_rules! expand_r2d2 {
        ($($tt:tt)*) => {$($tt)*};
    }

    #[doc(hidden)]
    #[macro_export]
    #[cfg(not(feature = "r2d2"))]
    macro_rules! expand_r2d2 {
        ($($tt:tt)*) => {};
    }

    #[doc(hidden)]
    #[macro_export]
    #[cfg(feature = "numeric")]
    macro_rules! expand_numeric {
        ($($tt:tt)*) => {$($tt)*};
    }

    #[doc(hidden)]
    #[macro_export]
    #[cfg(not(feature = "numeric"))]
    macro_rules! expand_numeric {
        ($($tt:tt)*) => {};
    }

    #[doc(hidden)]
    #[macro_export]
    #[cfg(feature = "chrono")]
    macro_rules! expand_chrono {
        ($($tt:tt)*) => {$($tt)*};
    }

    #[doc(hidden)]
    #[macro_export]
    #[cfg(not(feature = "chrono"))]
    macro_rules! expand_chrono {
        ($($tt:tt)*) => {};
    }

    #[doc(hidden)]
    #[macro_export]
    #[cfg(feature = "time")]
    macro_rules! expand_time {
        ($($tt:tt)*) => {$($tt)*};
    }

    #[doc(hidden)]
    #[macro_export]
    #[cfg(not(feature = "time"))]
    macro_rules! expand_time {
        ($($tt:tt)*) => {};
    }

    #[doc(hidden)]
    #[macro_export]
    #[cfg(feature = "jiff")]
    macro_rules! expand_jiff {
        ($($tt:tt)*) => {$($tt)*};
    }

    #[doc(hidden)]
    #[macro_export]
    #[cfg(not(feature = "jiff"))]
    macro_rules! expand_jiff {
        ($($tt:tt)*) => {};
    }

    pub use {expand_chrono, expand_jiff, expand_numeric, expand_r2d2, expand_time};

    #[doc(hidden)]
    pub use crate::types::enum_::{
        EnumMapping, EnumVariant, IntMapping, IntegerMappingHelper, StringMapping,
    };
}

#[doc(hidden)]
pub mod sql_type {
    #[doc(hidden)]
    pub use crate::types::enum_::{EnumMapping, EnumTypeMapping};
    #[doc(hidden)]
    pub use crate::{expand_mariadb, expand_mysql, expand_pg, expand_sqlite};
}

#[doc(hidden)]
pub mod has_query {
    #[doc(hidden)]
    pub use crate::{expand_mariadb, expand_mysql, expand_pg, expand_sqlite};
}

#[doc(hidden)]
pub mod enum_ {
    #[doc(hidden)]
    pub use crate::{expand_mariadb, expand_mysql, expand_pg, expand_sqlite};

    #[doc(hidden)]
    pub use crate::types::enum_::{EnumMapping, EnumVariant};
}

#[doc(hidden)]
pub mod selectable {
    #[doc(hidden)]
    pub use crate::deserialize::SqlTypeLikeMarker;

    #[doc(hidden)]
    pub const fn __diesel_check_field<__T, __ST, __DB>()
    where
        __T: diesel::deserialize::FromSqlRow<__ST, __DB>,
        __DB: diesel::backend::Backend,
    {
    }
}
