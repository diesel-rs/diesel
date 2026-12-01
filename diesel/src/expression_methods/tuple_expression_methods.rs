use crate::dsl;
use crate::expression::Expression;
use crate::expression::array_comparison::{AsInExpression, In, NotIn};
use crate::expression::grouped::Grouped;
use crate::sql_types::SqlType;

/// Methods present on tuples of expressions, which compare the tuple as one
/// row value such as `(a, b)`.
///
/// This trait is implemented for tuples whose elements are single value
/// expressions, such as the columns of a composite key.
pub trait TupleExpressionMethods: Expression + Sized {
    /// Creates a SQL `IN` statement comparing a row value against a list
    /// of rows or a subquery selecting a tuple of the same SQL types.
    ///
    /// The query renders as `(a, b) IN ((?, ?), (?, ?))` on every backend.
    /// Each row matches only as a whole, unlike filtering each column with
    /// its own [`eq_any`](crate::ExpressionMethods::eq_any()).
    ///
    /// # Example
    ///
    /// ```rust
    /// # include!("../doctest_setup.rs");
    /// #
    /// # // Reading the query result requires reading memory allocated by the
    /// # // native sqlite library, which miri cannot track provenance for.
    /// # #[cfg(miri)]
    /// # fn main() {}
    /// # #[cfg(not(miri))]
    /// # fn main() {
    /// #     use schema::users;
    /// #     let connection = &mut establish_connection();
    /// let data = users::table
    ///     .select(users::name)
    ///     .filter((users::id, users::name).eq_any(vec![(1, "Sean"), (2, "Sean")]));
    /// assert_eq!(Ok(vec!["Sean".to_string()]), data.load(connection));
    ///
    /// // An empty list matches no row
    /// let data = users::table
    ///     .select(users::id)
    ///     .filter((users::id, users::name).eq_any(Vec::<(i32, &str)>::new()));
    /// assert_eq!(Ok(vec![]), data.load::<i32>(connection));
    /// # }
    /// ```
    #[doc(alias = "in")]
    fn eq_any<T>(self, values: T) -> dsl::EqAny<Self, T>
    where
        Self::SqlType: SqlType,
        T: AsInExpression<Self::SqlType>,
    {
        Grouped(In::new(self, values.as_in_expression()))
    }

    /// Creates a SQL `NOT IN` statement comparing a row value against a
    /// list of rows or a subquery selecting a tuple of the same SQL types.
    ///
    /// # Example
    ///
    /// ```rust
    /// # include!("../doctest_setup.rs");
    /// #
    /// # // Reading the query result requires reading memory allocated by the
    /// # // native sqlite library, which miri cannot track provenance for.
    /// # #[cfg(miri)]
    /// # fn main() {}
    /// # #[cfg(not(miri))]
    /// # fn main() {
    /// #     use schema::users;
    /// #     let connection = &mut establish_connection();
    /// let data = users::table
    ///     .select(users::name)
    ///     .filter((users::id, users::name).ne_all(vec![(1, "Sean"), (2, "Sean")]));
    /// assert_eq!(Ok(vec!["Tess".to_string()]), data.load(connection));
    ///
    /// // An empty list excludes no row
    /// let data = users::table
    ///     .select(users::id)
    ///     .filter((users::id, users::name).ne_all(Vec::<(i32, &str)>::new()));
    /// assert_eq!(Ok(vec![1, 2]), data.load::<i32>(connection));
    /// # }
    /// ```
    #[doc(alias = "in")]
    fn ne_all<T>(self, values: T) -> dsl::NeAny<Self, T>
    where
        Self::SqlType: SqlType,
        T: AsInExpression<Self::SqlType>,
    {
        Grouped(NotIn::new(self, values.as_in_expression()))
    }
}
