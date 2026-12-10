use super::Sqlite;
use crate::serialize::ToSql;
use alloc::boxed::Box;
use core::error::Error;

/// A value a custom SQLite function implementation may return
///
/// The closure passed to `register_impl` and the other registration
/// functions generated for a function declared with
/// [`#[declare_sql_function]`](crate::declare_sql_function) may return
/// either a value implementing [`ToSql<ST, Sqlite>`](ToSql), or a
/// `Result<T, E>` of such a value whose `E` converts into
/// `Box<dyn Error + Send + Sync>`, as `String`, `&str` and error types do.
/// `Ok` values are returned to SQLite as is, while `Err(error)` fails the
/// statement evaluating the function, and the statement returns a
/// [`DatabaseError`](crate::result::Error::DatabaseError) carrying `error`'s
/// message.
///
/// `Marker` tells the two cases apart and is inferred, so it never needs to
/// be named.
///
/// This trait is sealed and cannot be implemented outside of Diesel.
pub trait SqliteFunctionReturn<ST, Marker>: private::Sealed<Marker> {
    #[doc(hidden)]
    type Value: ToSql<ST, Sqlite>;

    #[doc(hidden)]
    fn into_result(self) -> Result<Self::Value, Box<dyn Error + Send + Sync>>;
}

impl<ST, T> SqliteFunctionReturn<ST, private::ValueMarker> for T
where
    T: ToSql<ST, Sqlite>,
{
    type Value = T;

    fn into_result(self) -> Result<T, Box<dyn Error + Send + Sync>> {
        Ok(self)
    }
}

impl<ST, T, E> SqliteFunctionReturn<ST, private::ResultMarker> for Result<T, E>
where
    T: ToSql<ST, Sqlite>,
    E: Into<Box<dyn Error + Send + Sync>>,
{
    type Value = T;

    fn into_result(self) -> Result<T, Box<dyn Error + Send + Sync>> {
        self.map_err(Into::into)
    }
}

mod private {
    #[derive(Debug, Clone, Copy)]
    pub struct ValueMarker;

    #[derive(Debug, Clone, Copy)]
    pub struct ResultMarker;

    pub trait Sealed<Marker> {}
    impl<T> Sealed<ValueMarker> for T {}
    impl<T, E> Sealed<ResultMarker> for Result<T, E> {}
}
