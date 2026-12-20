mod date_and_time;
mod enum_;
#[cfg(all(feature = "__sqlite-shared", feature = "serde_json"))]
mod json;
mod numeric;

#[cfg(feature = "__sqlite-shared")]
use alloc::boxed::Box;

use super::Sqlite;
use super::connection::SqliteValue;
use crate::deserialize::{self, FromSql, FromSqlRef, Queryable};
use crate::expression::AsExpression;
use crate::query_builder::QueryId;
use crate::serialize::{self, IsNull, Output, ToSql};
use crate::sql_types;
use crate::sql_types::SqlType;

/// The returned pointer is *only* valid for the lifetime to the argument of
/// `from_sql`. This impl is intended for uses where you want to write a new
/// impl in terms of `String`, but don't want to allocate. We have to return a
/// raw pointer instead of a reference with a lifetime due to the structure of
/// `FromSql`
#[cfg(feature = "__sqlite-shared")]
impl FromSql<sql_types::VarChar, Sqlite> for *const str {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        let text = value.read_text();
        Ok(text as *const _)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl<'a> FromSqlRef<'a, sql_types::VarChar, Sqlite> for &'a str {
    fn from_sql(value: &'a mut SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        Ok(value.as_utf8_str()?)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl Queryable<sql_types::VarChar, Sqlite> for *const str {
    type Row = Self;

    fn build(row: Self::Row) -> deserialize::Result<Self> {
        Ok(row)
    }
}

/// The returned pointer is *only* valid for the lifetime to the argument of
/// `from_sql`. This impl is intended for uses where you want to write a new
/// impl in terms of `Vec<u8>`, but don't want to allocate. We have to return a
/// raw pointer instead of a reference with a lifetime due to the structure of
/// `FromSql`
#[cfg(feature = "__sqlite-shared")]
impl FromSql<sql_types::Binary, Sqlite> for *const [u8] {
    fn from_sql(mut bytes: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        let bytes = bytes.read_blob();
        Ok(bytes as *const _)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl<'a> FromSqlRef<'a, sql_types::Binary, Sqlite> for &'a [u8] {
    fn from_sql(value: &'a mut SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        Ok(value.read_blob())
    }
}

#[cfg(feature = "__sqlite-shared")]
impl Queryable<sql_types::Binary, Sqlite> for *const [u8] {
    type Row = Self;

    fn build(row: Self::Row) -> deserialize::Result<Self> {
        Ok(row)
    }
}

#[cfg(feature = "__sqlite-shared")]
#[allow(clippy::cast_possible_truncation)] // we want to truncate here
impl FromSql<sql_types::SmallInt, Sqlite> for i16 {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        Ok(value.read_integer() as i16)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl FromSql<sql_types::Integer, Sqlite> for i32 {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        Ok(value.read_integer())
    }
}

#[cfg(feature = "__sqlite-shared")]
impl FromSql<sql_types::Bool, Sqlite> for bool {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        Ok(value.read_integer() != 0)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl FromSql<sql_types::BigInt, Sqlite> for i64 {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        Ok(value.read_long())
    }
}

#[cfg(feature = "__sqlite-shared")]
#[allow(clippy::cast_possible_truncation)] // we want to truncate here
impl FromSql<sql_types::Float, Sqlite> for f32 {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        Ok(value.read_double() as f32)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl FromSql<sql_types::Double, Sqlite> for f64 {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        Ok(value.read_double())
    }
}

#[cfg(feature = "__sqlite-shared")]
impl ToSql<sql_types::Bool, Sqlite> for bool {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        let int_value = if *self { &1 } else { &0 };
        <i32 as ToSql<sql_types::Integer, Sqlite>>::to_sql(int_value, out)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl ToSql<sql_types::Text, Sqlite> for str {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        out.set_value(self);
        Ok(IsNull::No)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl ToSql<sql_types::Binary, Sqlite> for [u8] {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        out.set_value(self);
        Ok(IsNull::No)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl ToSql<sql_types::SmallInt, Sqlite> for i16 {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        out.set_value(*self as i32);
        Ok(IsNull::No)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl ToSql<sql_types::Integer, Sqlite> for i32 {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        out.set_value(*self);
        Ok(IsNull::No)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl ToSql<sql_types::BigInt, Sqlite> for i64 {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        out.set_value(*self);
        Ok(IsNull::No)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl ToSql<sql_types::Float, Sqlite> for f32 {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        if self.is_nan() {
            // SQLite stores a bound NaN as NULL instead of reporting an error.
            return Err(Box::from("SQLite does not support NaN values"));
        }
        out.set_value(*self as f64);
        Ok(IsNull::No)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl ToSql<sql_types::Double, Sqlite> for f64 {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        if self.is_nan() {
            // SQLite stores a bound NaN as NULL instead of reporting an error.
            return Err(Box::from("SQLite does not support NaN values"));
        }
        out.set_value(*self);
        Ok(IsNull::No)
    }
}

/// The SQLite timestamp with time zone type
///
/// ### [`ToSql`] impls
///
/// - [`chrono::NaiveDateTime`] with `feature = "chrono"`
/// - [`chrono::DateTime`] with `feature = "chrono"`
/// - [`time::PrimitiveDateTime`] with `feature = "time"`
/// - [`time::OffsetDateTime`] with `feature = "time"`
///
/// ### [`FromSql`] impls
///
/// - [`chrono::NaiveDateTime`] with `feature = "chrono"`
/// - [`chrono::DateTime`] with `feature = "chrono"`
/// - [`time::PrimitiveDateTime`] with `feature = "time"`
/// - [`time::OffsetDateTime`] with `feature = "time"`
///
/// [`ToSql`]: crate::serialize::ToSql
/// [`FromSql`]: crate::deserialize::FromSql
#[cfg_attr(
    feature = "chrono",
    doc = " [`chrono::NaiveDateTime`]: chrono::naive::NaiveDateTime"
)]
#[cfg_attr(
    not(feature = "chrono"),
    doc = " [`chrono::NaiveDateTime`]: https://docs.rs/chrono/0.4.19/chrono/naive/struct.NaiveDateTime.html"
)]
#[cfg_attr(feature = "chrono", doc = " [`chrono::DateTime`]: chrono::DateTime")]
#[cfg_attr(
    not(feature = "chrono"),
    doc = " [`chrono::DateTime`]: https://docs.rs/chrono/0.4.19/chrono/struct.DateTime.html"
)]
#[cfg_attr(
    feature = "time",
    doc = " [`time::PrimitiveDateTime`]: time::PrimitiveDateTime"
)]
#[cfg_attr(
    not(feature = "time"),
    doc = " [`time::PrimitiveDateTime`]: https://docs.rs/time/0.3.9/time/struct.PrimitiveDateTime.html"
)]
#[cfg_attr(
    feature = "time",
    doc = " [`time::OffsetDateTime`]: time::OffsetDateTime"
)]
#[cfg_attr(
    not(feature = "time"),
    doc = " [`time::OffsetDateTime`]: https://docs.rs/time/0.3.9/time/struct.OffsetDateTime.html"
)]
#[derive(Debug, Clone, Copy, Default, QueryId, SqlType)]
#[diesel(sqlite_type(name = "Text"))]
#[cfg(feature = "__sqlite-shared")]
pub struct Timestamptz;

/// The SQL type for JSON validation flags
///
/// This type is backed by an Integer in SQLite.
///
/// ### [`ToSql`] impls
///
/// - [`JsonValidFlag`]
///
/// [`ToSql`]: crate::serialize::ToSql
#[derive(Debug, Clone, Copy, Default, QueryId, SqlType)]
#[diesel(sqlite_type(name = "Integer"))]
#[cfg(feature = "__sqlite-shared")]
pub struct JsonValidFlags;

/// Flags for the `json_valid` function
///
/// These flags define what is meant by "well-formed" JSON when validating.
///
/// The following bits are currently defined:
/// - `0x01` → The input is text that strictly complies with canonical RFC-8259 JSON, without any extensions.
/// - `0x02` → The input is text that is JSON with JSON5 extensions.
/// - `0x04` → The input is a BLOB that superficially appears to be JSONB.
/// - `0x08` → The input is a BLOB that strictly conforms to the internal JSONB format.
///
/// By combining bits, the following useful values can be derived:
/// - `Rfc8259Json` (1) → X is RFC-8259 JSON text
/// - `Json5` (2) → X is JSON5 text
/// - `JsonbLike` (4) → X is probably JSONB
/// - `Rfc8259JsonOrJsonb` (5) → X is RFC-8259 JSON text or JSONB
/// - `Json5OrJsonb` (6) → X is JSON5 text or JSONB (recommended for most use cases)
/// - `JsonbStrict` (8) → X is strictly conforming JSONB
/// - `Rfc8259JsonOrJsonbStrict` (9) → X is RFC-8259 or strictly conforming JSONB
/// - `Json5OrJsonbStrict` (10) → X is JSON5 or strictly conforming JSONB
#[derive(Debug, Clone, Copy, AsExpression)]
#[diesel(sql_type = JsonValidFlags)]
#[cfg(feature = "__sqlite-shared")]
#[non_exhaustive]
pub enum JsonValidFlag {
    /// X is RFC-8259 JSON text (flag = 1)
    Rfc8259Json = 1,
    /// X is JSON5 text (flag = 2)
    Json5 = 2,
    /// X is probably JSONB (flag = 4)
    JsonbLike = 4,
    /// X is RFC-8259 JSON text or JSONB (flag = 5)
    Rfc8259JsonOrJsonb = 5,
    /// X is JSON5 text or JSONB (flag = 6, recommended for most use cases)
    Json5OrJsonb = 6,
    /// X is strictly conforming JSONB (flag = 8)
    JsonbStrict = 8,
    /// X is RFC-8259 or strictly conforming JSONB (flag = 9)
    Rfc8259JsonOrJsonbStrict = 9,
    /// X is JSON5 or strictly conforming JSONB (flag = 10)
    Json5OrJsonbStrict = 10,
}

#[cfg(feature = "__sqlite-shared")]
impl ToSql<JsonValidFlags, Sqlite> for JsonValidFlag {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        out.set_value(*self as i32);
        Ok(IsNull::No)
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use crate::prelude::*;

    table! {
        nan_values (id) {
            id -> Integer,
            float_value -> Nullable<Float>,
            double_value -> Nullable<Double>,
        }
    }

    #[test]
    fn binding_nan_is_an_error_instead_of_storing_null() {
        let conn = &mut SqliteConnection::establish(":memory:").unwrap();
        crate::sql_query(
            "CREATE TABLE nan_values (id INTEGER PRIMARY KEY, float_value REAL, double_value REAL)",
        )
        .execute(conn)
        .unwrap();

        let double_result = crate::insert_into(nan_values::table)
            .values(nan_values::double_value.eq(Some(f64::NAN)))
            .execute(conn);
        assert!(double_result.is_err(), "got {double_result:?}");

        let float_result = crate::insert_into(nan_values::table)
            .values(nan_values::float_value.eq(Some(f32::NAN)))
            .execute(conn);
        assert!(float_result.is_err(), "got {float_result:?}");

        // Finite values and NULL still round-trip as before.
        crate::insert_into(nan_values::table)
            .values((
                nan_values::float_value.eq(Some(1.5_f32)),
                nan_values::double_value.eq(Some(2.5_f64)),
            ))
            .execute(conn)
            .unwrap();
        crate::insert_into(nan_values::table)
            .values(nan_values::double_value.eq(None::<f64>))
            .execute(conn)
            .unwrap();
        let rows = nan_values::table
            .select((nan_values::float_value, nan_values::double_value))
            .load::<(Option<f32>, Option<f64>)>(conn)
            .unwrap();
        assert_eq!(rows, vec![(Some(1.5), Some(2.5)), (None, None)]);
    }
}
