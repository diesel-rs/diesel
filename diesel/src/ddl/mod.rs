//! Types to build DDL statements.

mod drop_table;

use crate::query_source::Table;

pub use self::drop_table::DropTableStatement;
#[cfg(feature = "i-implement-a-third-party-backend-and-opt-into-breaking-changes")]
pub use self::drop_table::SupportsDropTableCascade;
#[doc(hidden)]
pub use self::drop_table::{Cascade, IfExists};

/// Methods to build table-level DDL statements.
pub trait TableDdl: Table {
    /// Creates a `DROP TABLE` statement for this table.
    ///
    /// # Examples
    ///
    /// ```rust
    /// # include!("../doctest_setup.rs");
    /// # use schema::users;
    /// # fn main() {
    /// let query = users::table.drop_table();
    /// let sql = diesel::debug_query::<DB, _>(&query).to_string();
    /// # if cfg!(feature = "postgres") {
    /// assert_eq!(r#"DROP TABLE "users" -- binds: []"#, sql);
    /// # } else {
    /// assert_eq!("DROP TABLE `users` -- binds: []", sql);
    /// # }
    /// # }
    /// ```
    fn drop_table(self) -> DropTableStatement<Self> {
        DropTableStatement::new(self)
    }
}

impl<T> TableDdl for T where T: Table {}
