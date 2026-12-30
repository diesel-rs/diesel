mod date_and_time;
mod enum_;
#[cfg(all(feature = "__sqlite-shared", feature = "serde_json"))]
mod json;
mod numeric;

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
impl FromSql<sql_types::SmallInt, Sqlite> for i16 {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        // refuses a value outside the range of `i16` instead of wrapping it
        read_small_integer(&mut value, "a 16 bit integer")
    }
}

#[cfg(feature = "__sqlite-shared")]
impl FromSql<sql_types::Integer, Sqlite> for i32 {
    fn from_sql(mut value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        read_small_integer(&mut value, "a 32 bit integer")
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
        read_i64(&mut value)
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
        out.set_value(*self as f64);
        Ok(IsNull::No)
    }
}

#[cfg(feature = "__sqlite-shared")]
impl ToSql<sql_types::Double, Sqlite> for f64 {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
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

/// Reads a value as a 64 bit integer, refusing a REAL outside the range of
/// `i64`, which SQLite would clamp to `i64::MIN` or `i64::MAX`. SQLite turns an
/// integer expression that overflows into such a REAL.
#[cfg(feature = "__sqlite-shared")]
fn read_i64(value: &mut SqliteValue<'_, '_, '_>) -> deserialize::Result<i64> {
    if value.value_type() == Some(super::SqliteType::Double) {
        let float = value.read_double();
        // -2^63 and 2^63, both exact as f64
        if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&float) {
            return Err(alloc::format!("{float} is out of range for a 64 bit integer").into());
        }
    }
    Ok(value.read_long())
}

/// Reads a value as an integer type smaller than `i64`, refusing a value
/// outside its range instead of wrapping it.
#[cfg(feature = "__sqlite-shared")]
fn read_small_integer<T>(value: &mut SqliteValue<'_, '_, '_>, name: &str) -> deserialize::Result<T>
where
    T: TryFrom<i64>,
{
    let long = read_i64(value)?;
    T::try_from(long).map_err(|_| alloc::format!("{long} is out of range for {name}").into())
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use crate::dsl::sql;
    use crate::prelude::*;
    use crate::sql_types::{BigInt, Integer, SmallInt};

    fn connection() -> SqliteConnection {
        SqliteConnection::establish(":memory:").unwrap()
    }

    #[test]
    fn integers_in_range_load() {
        let conn = &mut connection();
        let small = sql::<SmallInt>("SELECT -32768").get_result::<i16>(conn);
        assert_eq!(small.unwrap(), i16::MIN);
        let small = sql::<SmallInt>("SELECT 32767").get_result::<i16>(conn);
        assert_eq!(small.unwrap(), i16::MAX);
        let int = sql::<Integer>("SELECT -2147483648").get_result::<i32>(conn);
        assert_eq!(int.unwrap(), i32::MIN);
        let int = sql::<Integer>("SELECT 2147483647").get_result::<i32>(conn);
        assert_eq!(int.unwrap(), i32::MAX);
        let big = sql::<BigInt>("SELECT -9223372036854775808").get_result::<i64>(conn);
        assert_eq!(big.unwrap(), i64::MIN);
        let big = sql::<BigInt>("SELECT 9223372036854775807").get_result::<i64>(conn);
        assert_eq!(big.unwrap(), i64::MAX);
        // a REAL in range still loads, truncated as before
        let big = sql::<BigInt>("SELECT 2.5").get_result::<i64>(conn);
        assert_eq!(big.unwrap(), 2);
    }

    #[test]
    // A failed load reads the column name from memory allocated by the native
    // sqlite library, whose provenance Miri cannot track with
    // `-Zmiri-native-lib`.
    #[cfg_attr(miri, ignore)]
    fn i16_out_of_range_is_an_error() {
        let conn = &mut connection();
        for query in ["SELECT 32768", "SELECT -32769", "SELECT 65537"] {
            let r = sql::<SmallInt>(query).get_result::<i16>(conn);
            assert!(r.is_err(), "{query} gave {r:?}");
        }
    }

    #[test]
    // A failed load reads the column name from memory allocated by the native
    // sqlite library, whose provenance Miri cannot track with
    // `-Zmiri-native-lib`.
    #[cfg_attr(miri, ignore)]
    fn i32_out_of_range_is_an_error() {
        let conn = &mut connection();
        // 2^32 + 1 used to load as 1
        for query in [
            "SELECT 4294967297",
            "SELECT 2147483648",
            "SELECT -2147483649",
        ] {
            let r = sql::<Integer>(query).get_result::<i32>(conn);
            assert!(r.is_err(), "{query} gave {r:?}");
        }
    }

    #[test]
    // A failed load reads the column name from memory allocated by the native
    // sqlite library, whose provenance Miri cannot track with
    // `-Zmiri-native-lib`.
    #[cfg_attr(miri, ignore)]
    fn i64_overflow_is_an_error() {
        let conn = &mut connection();
        // SQLite turns the overflowing product into the REAL 9.995e18, which
        // used to load as i64::MAX
        for query in [
            "SELECT 1999 * 5000000000000000",
            "SELECT -1999 * 5000000000000000",
            "SELECT 9223372036854775808.0",
        ] {
            let r = sql::<BigInt>(query).get_result::<i64>(conn);
            assert!(r.is_err(), "{query} gave {r:?}");
        }
    }
}
