use super::bind_collector::OwnedSqliteBindValue;
use super::functions::{FunctionArgument, FunctionRow, process_sql_function_result};
use super::{Sqlite, SqliteBindValue, SqliteConnection, virtual_table};
use crate::deserialize::{self, FromSqlRow, StaticallySizedRow};
use crate::query_builder::QueryBuilder;
use crate::query_source::{QueryRelation, QueryRelationField};
use crate::result::{Error, QueryResult};
use crate::row::{PartialRow, Row, RowIndex, RowSealed};
use crate::serialize::ToSql;
use crate::sql_types::HasSqlType;
use crate::sqlite::{BorrowedSqliteConnection, SqliteFunctionBehavior, SqliteQueryBuilder};
use alloc::ffi::CString;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

type Implementation = dyn Fn(
        &mut BorrowedSqliteConnection,
        &SqliteFunctionArguments<'_>,
        &mut SqliteTableFunctionRows,
    ) -> QueryResult<()>
    + Send
    + Sync;

/// A SQLite table-valued function, built with [`SqliteTableFunction::builder`].
///
/// It names the function, its result columns and its parameters, holds its implementation, and is validated once
/// when it is built. It can be registered on any number of connections with
/// [`SqliteConnection::register_table_function`], which share the implementation.
///
/// See SQLite's [table-valued functions](https://sqlite.org/vtab.html#tabfunc2).
#[derive(Clone)]
pub struct SqliteTableFunction {
    pub(super) name: CString,
    pub(super) declaration: CString,
    pub(super) columns: usize,
    pub(super) parameters: usize,
    pub(super) behavior: SqliteFunctionBehavior,
    implementation: Arc<Implementation>,
}

impl core::fmt::Debug for SqliteTableFunction {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("SqliteTableFunction")
            .field("name", &self.name)
            .field("declaration", &self.declaration)
            .field("behavior", &self.behavior)
            .finish_non_exhaustive()
    }
}

impl SqliteTableFunction {
    /// Starts building the table-valued function called `name` in SQL.
    pub fn builder(name: impl Into<String>) -> SqliteTableFunctionBuilder {
        SqliteTableFunctionBuilder {
            name: name.into(),
            columns: Vec::new(),
            parameters: Vec::new(),
            behavior: SqliteFunctionBehavior::empty(),
            implementation: None,
        }
    }

    /// Runs the implementation for one call and returns its rows' values, row after row.
    pub(super) fn call(
        &self,
        connection: &mut BorrowedSqliteConnection,
        row: &FunctionRow<'_>,
    ) -> QueryResult<Vec<OwnedSqliteBindValue>> {
        let mut rows = SqliteTableFunctionRows {
            values: Vec::new(),
            columns: self.columns,
        };
        (self.implementation)(connection, &SqliteFunctionArguments { row }, &mut rows)?;
        Ok(rows.values)
    }
}

/// Builds a [`SqliteTableFunction`].
#[derive(Clone)]
#[must_use = "a builder does nothing until `build` is called"]
pub struct SqliteTableFunctionBuilder {
    name: String,
    columns: Vec<String>,
    parameters: Vec<String>,
    behavior: SqliteFunctionBehavior,
    implementation: Option<Arc<Implementation>>,
}

impl core::fmt::Debug for SqliteTableFunctionBuilder {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("SqliteTableFunctionBuilder")
            .field("name", &self.name)
            .field("columns", &self.columns)
            .field("parameters", &self.parameters)
            .field("behavior", &self.behavior)
            .field("implementation", &self.implementation.is_some())
            .finish()
    }
}

impl SqliteTableFunctionBuilder {
    /// Appends a result column.
    ///
    /// Every row the function returns has one value per result column, in the order the columns were added.
    pub fn column(mut self, name: impl Into<String>) -> Self {
        self.columns.push(name.into());
        self
    }

    /// Appends a parameter.
    ///
    /// SQLite exposes parameters as hidden columns. Every call must bind each of them with `=`, either through
    /// positional arguments in `FROM name(...)` or through a filter, and a query leaving one unbound fails to prepare.
    /// The function receives the arguments in the order the parameters were added.
    pub fn parameter(mut self, name: impl Into<String>) -> Self {
        self.parameters.push(name.into());
        self
    }

    /// Sets the behavior flags, empty by default.
    ///
    /// Only [`INNOCUOUS`](SqliteFunctionBehavior::INNOCUOUS) and [`DIRECTONLY`](SqliteFunctionBehavior::DIRECTONLY)
    /// apply to table-valued functions.
    pub fn behavior(mut self, behavior: SqliteFunctionBehavior) -> Self {
        self.behavior = behavior;
        self
    }

    /// Sets the implementation, which is required.
    ///
    /// Each call runs `implementation` once with the call's arguments and collects every row it pushes before the
    /// query reads the first. `implementation` may query its borrowed connection, including calling the same table
    /// function recursively. Errors it returns and panics when unwinding is enabled fail the calling statement.
    ///
    /// Like [`sql_query`](crate::sql_query), this API does not check SQL types at compile time. The caller must
    /// ensure that argument deserialization, pushed values, and query declarations agree.
    pub fn implementation<F>(mut self, implementation: F) -> Self
    where
        F: Fn(
                &mut BorrowedSqliteConnection,
                &SqliteFunctionArguments<'_>,
                &mut SqliteTableFunctionRows,
            ) -> QueryResult<()>
            + Send
            + Sync
            + core::panic::UnwindSafe
            + 'static,
    {
        self.implementation = Some(Arc::new(implementation));
        self
    }

    /// Validates the function.
    ///
    /// # Errors
    ///
    /// Fails when the function has no implementation or no result column, when two column or parameter names are
    /// equal under ASCII case-insensitive comparison, when a name contains a NUL byte, or when the behavior has a flag
    /// other than `INNOCUOUS` and `DIRECTONLY`.
    pub fn build(self) -> QueryResult<SqliteTableFunction> {
        let Self {
            name,
            columns,
            parameters,
            behavior,
            implementation,
        } = self;
        let Some(implementation) = implementation else {
            return Err(declaration_error(format!("`{name}` has no implementation")));
        };
        let unsupported =
            behavior - (SqliteFunctionBehavior::INNOCUOUS | SqliteFunctionBehavior::DIRECTONLY);
        if !unsupported.is_empty() {
            return Err(declaration_error(format!(
                "table-valued functions do not support {unsupported:?}"
            )));
        }
        if columns.is_empty() {
            return Err(declaration_error(format!(
                "`{name}` must return at least one column"
            )));
        }
        let names = || columns.iter().chain(&parameters);
        for (index, column) in names().enumerate() {
            if names()
                .take(index)
                .any(|previous| previous.eq_ignore_ascii_case(column))
            {
                return Err(declaration_error(format!(
                    "`{name}` declares duplicate column `{column}`"
                )));
            }
        }
        Ok(SqliteTableFunction {
            declaration: table_declaration(&columns, &parameters)?,
            name: CString::new(name)?,
            columns: columns.len(),
            parameters: parameters.len(),
            behavior,
            implementation,
        })
    }
}

/// The positional arguments of a SQLite table function call.
///
/// Arguments implement [`Row`] in parameter declaration order and can be deserialized with
/// [`FromSqlRow`](crate::deserialize::FromSqlRow). They have no field names, so name lookup always returns `None`.
pub struct SqliteFunctionArguments<'a> {
    row: &'a FunctionRow<'a>,
}

impl core::fmt::Debug for SqliteFunctionArguments<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("SqliteFunctionArguments")
            .field("field_count", &self.row.field_count())
            .finish_non_exhaustive()
    }
}

impl RowSealed for SqliteFunctionArguments<'_> {}

impl<'a> Row<'a, Sqlite> for SqliteFunctionArguments<'a> {
    type Field<'field>
        = FunctionArgument<'field>
    where
        'a: 'field,
        Self: 'field;
    type InnerPartialRow = Self;

    fn field_count(&self) -> usize {
        self.row.field_count()
    }

    fn get<'field, Index>(&'field self, index: Index) -> Option<Self::Field<'field>>
    where
        'a: 'field,
        Self: RowIndex<Index>,
    {
        self.row.get(self.idx(index)?)
    }

    fn partial_row(&self, range: core::ops::Range<usize>) -> PartialRow<'_, Self> {
        PartialRow::new(self, range)
    }
}

impl RowIndex<usize> for SqliteFunctionArguments<'_> {
    fn idx(&self, index: usize) -> Option<usize> {
        self.row.idx(index)
    }
}

impl RowIndex<&str> for SqliteFunctionArguments<'_> {
    fn idx(&self, _index: &str) -> Option<usize> {
        None
    }
}

mod private {
    pub trait Tuple {}
    pub trait ColumnNames {}
    pub trait ResultRow<SqlType> {}
}

#[doc(hidden)]
pub trait SqliteTableFunctionColumnNames: private::ColumnNames {
    fn names() -> Vec<&'static str>;
}

#[doc(hidden)]
pub trait SqliteTableFunctionArgs<SqlType>: private::Tuple + Sized {
    fn arguments(row: &SqliteFunctionArguments<'_>) -> deserialize::Result<Self>;
}

impl private::Tuple for () {}

impl SqliteTableFunctionArgs<()> for () {
    fn arguments(_row: &SqliteFunctionArguments<'_>) -> deserialize::Result<Self> {
        Ok(())
    }
}

/// A tuple containing one serializable value per table function result column.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is no row of the result columns typed `{SqlType}`",
    note = "a row is a tuple with one value per result column, in column order"
)]
pub trait SqliteTableFunctionRow<SqlType>: private::ResultRow<SqlType> {
    #[doc(hidden)]
    fn push_to(&self, rows: &mut SqliteTableFunctionRows) -> QueryResult<()>;
}

macro_rules! table_function_tuple_impls {
    ($(
        $Tuple:tt {
            $(($index:tt) -> $Value:ident, $SqlType:ident, $Unused:ident,)+
        }
    )+) => {
        $(
            impl<$($Value,)+> private::Tuple for ($($Value,)+) {}

            impl<$($Value,)+> private::ColumnNames for ($($Value,)+)
            where $($Value: QueryRelationField,)+ {}

            impl<$($Value,)+> SqliteTableFunctionColumnNames for ($($Value,)+)
            where $($Value: QueryRelationField,)+ {
                fn names() -> Vec<&'static str> {
                    alloc::vec![$(<$Value as QueryRelationField>::NAME,)+]
                }
            }

            impl<ArgumentsSqlType, $($Value,)+> SqliteTableFunctionArgs<ArgumentsSqlType> for ($($Value,)+)
            where Self: FromSqlRow<ArgumentsSqlType, Sqlite> + StaticallySizedRow<ArgumentsSqlType, Sqlite>,
            {
                fn arguments(row: &SqliteFunctionArguments<'_>) -> deserialize::Result<Self> {
                    Self::build_from_row(row)
                }
            }

            impl<$($Value,)+ $($SqlType,)+> private::ResultRow<($($SqlType,)+)> for ($($Value,)+)
            where
                $($Value: ToSql<$SqlType, Sqlite>,)+
                $(Sqlite: HasSqlType<$SqlType>,)+
            {}

            impl<$($Value,)+ $($SqlType,)+> SqliteTableFunctionRow<($($SqlType,)+)> for ($($Value,)+)
            where
                $($Value: ToSql<$SqlType, Sqlite>,)+
                $(Sqlite: HasSqlType<$SqlType>,)+
            {
                fn push_to(&self, rows: &mut SqliteTableFunctionRows) -> QueryResult<()> {
                    rows.push([$(SqliteBindValue {
                        inner: process_sql_function_result::<$SqlType, $Value>(&self.$index)?,
                    },)+])
                }
            }
        )+
    };
}

crate::for_each_tuple!(table_function_tuple_impls);

/// The rows one call of a SQLite table-valued function returns.
pub struct SqliteTableFunctionRows {
    values: Vec<OwnedSqliteBindValue>,
    columns: usize,
}

impl core::fmt::Debug for SqliteTableFunctionRows {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("SqliteTableFunctionRows")
            .field("rows", &(self.values.len() / self.columns))
            .field("columns", &self.columns)
            .finish_non_exhaustive()
    }
}

impl SqliteTableFunctionRows {
    /// Appends a row holding one value per result column, in declaration order.
    ///
    /// # Errors
    ///
    /// Fails without appending anything when the row does not hold exactly one value per result column.
    pub fn push<'a>(
        &mut self,
        row: impl IntoIterator<Item = SqliteBindValue<'a>>,
    ) -> QueryResult<()> {
        let start = self.values.len();
        self.values.extend(
            row.into_iter()
                .map(|value| OwnedSqliteBindValue::from(value.inner)),
        );
        let returned = self.values.len() - start;
        if returned != self.columns {
            self.values.truncate(start);
            return Err(Error::SerializationError(
                format!(
                    "a table-valued function row has {returned} values for {} columns",
                    self.columns
                )
                .into(),
            ));
        }
        Ok(())
    }
}

impl SqliteConnection {
    /// Registers the table-valued function `function` on this connection.
    ///
    /// Registering a name again replaces its function and clears the connection's statement cache.
    ///
    /// # Example
    ///
    /// ```rust
    /// # #[cfg(miri)]
    /// # fn main() {}
    /// # #[cfg(not(miri))]
    /// # fn main() -> diesel::QueryResult<()> {
    /// use diesel::prelude::*;
    /// use diesel::row::Row;
    /// use diesel::sql_types::Integer;
    /// use diesel::sqlite::{SqliteBindValue, SqliteFunctionBehavior, SqliteTableFunction};
    ///
    /// diesel::table! {
    ///     numbers (value) {
    ///         value -> Integer,
    ///         upper_bound -> Integer,
    ///     }
    /// }
    ///
    /// let numbers = SqliteTableFunction::builder("numbers")
    ///     .column("value")
    ///     .parameter("upper_bound")
    ///     .behavior(SqliteFunctionBehavior::INNOCUOUS)
    ///     .implementation(|_, arguments, rows| {
    ///         let upper_bound = arguments
    ///             .get_value::<Integer, i32, _>(0)
    ///             .map_err(diesel::result::Error::DeserializationError)?;
    ///         for value in 0..upper_bound {
    ///             rows.push([SqliteBindValue::from(value)])?;
    ///         }
    ///         Ok(())
    ///     })
    ///     .build()?;
    ///
    /// let mut connection = SqliteConnection::establish(":memory:").unwrap();
    /// connection.register_table_function(&numbers)?;
    ///
    /// let values = numbers::table
    ///     .filter(numbers::upper_bound.eq(3))
    ///     .select(numbers::value)
    ///     .order(numbers::value)
    ///     .load::<i32>(&mut connection)?;
    /// assert_eq!(values, vec![0, 1, 2]);
    /// # Ok(())
    /// # }
    /// ```
    pub fn register_table_function(&mut self, function: &SqliteTableFunction) -> QueryResult<()> {
        virtual_table::register(&self.raw_connection, function.clone())?;
        // Prepared statements retain the module they were compiled against.
        self.statement_cache.clear();
        Ok(())
    }

    /// Registers a table function declared with `#[query_source]`, typing its arguments and rows by its relation.
    #[doc(hidden)]
    pub fn register_declared_table_function<Relation, ArgsSqlType, Args, Rows, F>(
        &mut self,
        name: &str,
        parameters: &[&str],
        behavior: SqliteFunctionBehavior,
        function: F,
    ) -> QueryResult<()>
    where
        Relation: QueryRelation,
        Relation::AllColumns: SqliteTableFunctionColumnNames,
        Args: SqliteTableFunctionArgs<ArgsSqlType>,
        Rows: IntoIterator,
        Rows::Item: SqliteTableFunctionRow<Relation::SqlType>,
        F: Fn(&mut BorrowedSqliteConnection, Args) -> QueryResult<Rows>
            + Send
            + Sync
            + core::panic::UnwindSafe
            + 'static,
    {
        let builder = Relation::AllColumns::names()
            .into_iter()
            .fold(SqliteTableFunction::builder(name), |builder, column| {
                builder.column(column)
            });
        let declared = parameters
            .iter()
            .fold(builder, |builder, parameter| builder.parameter(*parameter))
            .behavior(behavior)
            .implementation(move |connection, arguments, rows| {
                let arguments = Args::arguments(arguments).map_err(Error::DeserializationError)?;
                for row in function(connection, arguments)? {
                    row.push_to(rows)?;
                }
                Ok(())
            })
            .build()?;
        self.register_table_function(&declared)
    }
}

fn declaration_error(message: String) -> Error {
    Error::QueryBuilderError(message.into())
}

/// Declares visible result columns followed by hidden parameter columns without type affinity.
fn table_declaration(columns: &[String], parameters: &[String]) -> QueryResult<CString> {
    let mut statement = SqliteQueryBuilder::new();
    statement.push_sql("CREATE TABLE x(");
    for (index, column) in columns.iter().enumerate() {
        if index > 0 {
            statement.push_sql(", ");
        }
        statement.push_identifier(column)?;
    }
    for parameter in parameters {
        statement.push_sql(", ");
        statement.push_identifier(parameter)?;
        statement.push_sql(" HIDDEN");
    }
    statement.push_sql(")");
    Ok(CString::new(statement.finish())?)
}
