use byteorder::*;
use core::num::NonZeroU32;
use std::io::Write;

use crate::deserialize::{self, FromSql, Queryable};
use crate::expression::{
    AppearsOnTable, AsExpression, Expression, SelectableExpression, TypedExpressionType,
    ValidGrouping,
};
use crate::pg::{Pg, PgValue};
use crate::query_builder::bind_collector::ByteWrapper;
use crate::query_builder::{AstPass, QueryFragment, QueryId};
use crate::result::QueryResult;
use crate::serialize::{self, IsNull, Output, ToSql, WriteTuple};
use crate::sql_types::{HasSqlType, Record, SqlType};
use tuplities::{FlattenNestedTuple, NestTuple, NestTupleRef};

/// Reads one record element, advancing `bytes` past it.
fn read_element<'a, T, ST>(bytes: &mut &'a [u8]) -> deserialize::Result<T>
where
    T: FromSql<ST, Pg>,
{
    // We could in theory validate the OID here, but that ignores cases like text vs varchar
    // where the representation is the same and we don't care which we got.
    let oid = NonZeroU32::new(bytes.read_u32::<NetworkEndian>()?).ok_or("Oid's aren't zero")?;
    let num_bytes = bytes.read_i32::<NetworkEndian>()?;

    if num_bytes == -1 {
        return T::from_nullable_sql(None);
    }
    let current: &'a [u8] = bytes;
    let (elem_bytes, rest) = current
        .split_at_checked(num_bytes.try_into()?)
        .ok_or_else(|| {
            format!(
                "Invalid element byte count: Expected at least {num_bytes} bytes, but only {} bytes were received",
                current.len()
            )
        })?;
    *bytes = rest;
    T::from_sql(PgValue::new_internal(elem_bytes, &oid))
}

/// Writes one record element, using `buffer` as scratch space.
fn write_element<T, ST>(
    value: &T,
    out: &mut Output<'_, '_, Pg>,
    buffer: &mut Vec<u8>,
) -> serialize::Result
where
    T: ToSql<ST, Pg>,
    Pg: HasSqlType<ST>,
{
    let oid = <Pg as HasSqlType<ST>>::metadata(out.metadata_lookup()).oid()?;
    out.write_u32::<NetworkEndian>(oid)?;
    let is_null = {
        let mut temp_buffer = Output::new(ByteWrapper(buffer), out.metadata_lookup());
        value.to_sql(&mut temp_buffer)?
    };

    if let IsNull::No = is_null {
        out.write_i32::<NetworkEndian>(buffer.len().try_into()?)?;
        out.write_all(buffer)?;
        buffer.clear();
    } else {
        out.write_i32::<NetworkEndian>(-1)?;
    }
    Ok(IsNull::No)
}

/// Nested tuple read element by element from a record body.
#[doc(hidden)]
pub trait NestedRecordFromSql<ST>: Sized {
    fn nested_from_sql(bytes: &mut &[u8]) -> deserialize::Result<Self>;
}

impl<H: FromSql<STH, Pg>, STH> NestedRecordFromSql<(STH,)> for (H,) {
    fn nested_from_sql(bytes: &mut &[u8]) -> deserialize::Result<Self> {
        Ok((read_element::<H, STH>(bytes)?,))
    }
}

impl<H, STH, T, STT> NestedRecordFromSql<(STH, STT)> for (H, T)
where
    H: FromSql<STH, Pg>,
    T: NestedRecordFromSql<STT>,
{
    fn nested_from_sql(bytes: &mut &[u8]) -> deserialize::Result<Self> {
        let head = read_element::<H, STH>(bytes)?;
        Ok((head, T::nested_from_sql(bytes)?))
    }
}

/// Nested tuple of element references written element by element as a record body.
#[doc(hidden)]
pub trait NestedWriteTuple<'b, ST> {
    fn nested_write(self, out: &mut Output<'_, '_, Pg>, buffer: &mut Vec<u8>) -> serialize::Result;
}

impl<'b, H, STH> NestedWriteTuple<'b, (STH,)> for (&'b H,)
where
    H: ToSql<STH, Pg>,
    Pg: HasSqlType<STH>,
{
    fn nested_write(self, out: &mut Output<'_, '_, Pg>, buffer: &mut Vec<u8>) -> serialize::Result {
        write_element::<H, STH>(self.0, out, buffer)
    }
}

impl<'b, H, STH, T, STT> NestedWriteTuple<'b, (STH, STT)> for (&'b H, T)
where
    H: ToSql<STH, Pg>,
    Pg: HasSqlType<STH>,
    T: NestedWriteTuple<'b, STT>,
{
    fn nested_write(self, out: &mut Output<'_, '_, Pg>, buffer: &mut Vec<u8>) -> serialize::Result {
        write_element::<H, STH>(self.0, out, buffer)?;
        self.1.nested_write(out, buffer)
    }
}

/// Nested tuple whose elements convert into expressions of the matching record field types.
#[doc(hidden)]
pub trait NestedRecordAsExpression<ST> {
    type Expression;

    fn nested_as_expression(self) -> Self::Expression;
}

impl<H, STH> NestedRecordAsExpression<(STH,)> for (H,)
where
    STH: SqlType + TypedExpressionType,
    H: AsExpression<STH>,
{
    type Expression = (H::Expression,);

    fn nested_as_expression(self) -> Self::Expression {
        (self.0.as_expression(),)
    }
}

impl<H, STH, T, STT> NestedRecordAsExpression<(STH, STT)> for (H, T)
where
    STH: SqlType + TypedExpressionType,
    H: AsExpression<STH>,
    T: NestedRecordAsExpression<STT>,
{
    type Expression = (H::Expression, T::Expression);

    fn nested_as_expression(self) -> Self::Expression {
        (self.0.as_expression(), self.1.nested_as_expression())
    }
}

macro_rules! tuple_impls {
    ($(
        $Tuple:tt {
            $(($idx:tt) -> $T:ident, $ST:ident, $TT:ident,)+
        }
    )+) => {$(
        #[cfg(feature = "postgres_backend")]
        impl<$($T,)+ $($ST,)+> FromSql<Record<($($ST,)+)>, Pg> for ($($T,)+)
        where
            tuplities::neplety!($($T),+): NestedRecordFromSql<tuplities::neplety!($($ST),+)>,
        {
            fn from_sql(value: PgValue<'_>) -> deserialize::Result<Self> {
                let mut bytes = value.as_bytes();
                let num_elements = bytes.read_i32::<NetworkEndian>()?;

                if num_elements != i32::from($Tuple) {
                    return Err(format!(
                        "Expected a tuple of {} elements, got {}",
                        $Tuple,
                        num_elements,
                    ).into());
                }

                let result = <tuplities::neplety!($($T),+) as NestedRecordFromSql<tuplities::neplety!($($ST),+)>>::nested_from_sql(&mut bytes)?.flatten();

                if bytes.is_empty() {
                    Ok(result)
                } else {
                    Err("Received too many bytes. This tuple likely contains \
                        an element of the wrong SQL type.".into())
                }
            }
        }

        #[cfg(feature = "postgres_backend")]
        impl<$($T,)+ $($ST,)+> Queryable<Record<($($ST,)+)>, Pg> for ($($T,)+)
        where Self: FromSql<Record<($($ST,)+)>, Pg>
        {
            type Row = Self;

            fn build(row: Self::Row) -> deserialize::Result<Self> {
                Ok(row)
            }
        }

        #[cfg(feature = "postgres_backend")]
        impl<$($T,)+ $($ST,)+> AsExpression<Record<($($ST,)+)>> for ($($T,)+)
        where
            tuplities::neplety!($($T),+): NestedRecordAsExpression<tuplities::neplety!($($ST),+)>,
            <tuplities::neplety!($($T),+) as NestedRecordAsExpression<tuplities::neplety!($($ST),+)>>::Expression: FlattenNestedTuple,
            PgTuple<<<tuplities::neplety!($($T),+) as NestedRecordAsExpression<tuplities::neplety!($($ST),+)>>::Expression as FlattenNestedTuple>::Flattened>:
                Expression<SqlType = Record<($($ST,)+)>>,
        {
            type Expression = PgTuple<<<tuplities::neplety!($($T),+) as NestedRecordAsExpression<tuplities::neplety!($($ST),+)>>::Expression as FlattenNestedTuple>::Flattened>;

            fn as_expression(self) -> Self::Expression {
                PgTuple(self.nest().nested_as_expression().flatten())
            }
        }

        #[cfg(feature = "postgres_backend")]
        impl<$($T,)+ $($ST,)+> WriteTuple<($($ST,)+)> for ($($T,)+)
        where
            for<'b> tuplities::neplety!($(&'b $T),+): NestedWriteTuple<'b, tuplities::neplety!($($ST),+)>,
        {
            fn write_tuple(&self, out: &mut Output<'_, '_, Pg>) -> serialize::Result {
                let mut buffer = Vec::new();
                out.write_i32::<NetworkEndian>(i32::from($Tuple))?;
                <_ as NestedWriteTuple<'_, tuplities::neplety!($($ST),+)>>::nested_write(self.nest_ref(), out, &mut buffer)?;
                Ok(IsNull::No)
            }
        }
    )+}
}

diesel::for_each_tuple!(tuple_impls);

#[derive(Debug, Clone, Copy, QueryId, ValidGrouping)]
pub struct PgTuple<T>(T);

impl<T> QueryFragment<Pg> for PgTuple<T>
where
    T: QueryFragment<Pg>,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> QueryResult<()> {
        out.push_sql("ROW(");
        self.0.walk_ast(out.reborrow())?;
        out.push_sql(")");
        Ok(())
    }
}

impl<T> Expression for PgTuple<T>
where
    T: Expression,
    T::SqlType: 'static,
{
    type SqlType = Record<T::SqlType>;
}

impl<T, QS> SelectableExpression<QS> for PgTuple<T>
where
    T: SelectableExpression<QS>,
    Self: AppearsOnTable<QS>,
{
}

impl<T, QS> AppearsOnTable<QS> for PgTuple<T>
where
    T: AppearsOnTable<QS>,
    Self: Expression,
{
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::sql;
    use crate::prelude::*;
    use crate::sql_types::*;
    use crate::test_helpers::*;

    #[diesel_test_helper::test]
    fn record_deserializes_correctly() {
        let conn = &mut pg_connection();

        let tup =
            sql::<Record<(Integer, Text)>>("SELECT (1, 'hi')").get_result::<(i32, String)>(conn);
        assert_eq!(Ok((1, String::from("hi"))), tup);

        let tup = sql::<Record<(Record<(Integer, Text)>, Integer)>>("SELECT ((2, 'bye'), 3)")
            .get_result::<((i32, String), i32)>(conn);
        assert_eq!(Ok(((2, String::from("bye")), 3)), tup);

        let tup = sql::<
            Record<(
                Record<(Nullable<Integer>, Nullable<Text>)>,
                Nullable<Integer>,
            )>,
        >("SELECT ((4, NULL), NULL)")
        .get_result::<((Option<i32>, Option<String>), Option<i32>)>(conn);
        assert_eq!(Ok(((Some(4), None), None)), tup);

        let tup = sql::<Record<(Integer,)>>("SELECT ROW(1)").get_result::<(i32,)>(conn);
        assert_eq!(Ok((1,)), tup);
    }

    #[diesel_test_helper::test]
    fn record_kinda_sorta_not_really_serializes_correctly() {
        let conn = &mut pg_connection();

        let tup = sql::<Record<(Integer, Text)>>("(1, 'hi')");
        let res = crate::select(tup.eq((1, "hi"))).get_result(conn);
        assert_eq!(Ok(true), res);

        let tup = sql::<Record<(Record<(Integer, Text)>, Integer)>>("((2, 'bye'::text), 3)");
        let res = crate::select(tup.eq(((2, "bye"), 3))).get_result(conn);
        assert_eq!(Ok(true), res);

        let tup = sql::<Record<(Integer,)>>("ROW(3)");
        let res = crate::select(tup.eq((3,))).get_result(conn);
        assert_eq!(Ok(true), res);

        let tup = sql::<
            Record<(
                Record<(Nullable<Integer>, Nullable<Text>)>,
                Nullable<Integer>,
            )>,
        >("((4, NULL::text), NULL::int4)");
        let res = crate::select(tup.is_not_distinct_from(((Some(4), None::<&str>), None::<i32>)))
            .get_result(conn);
        assert_eq!(Ok(true), res);
    }

    #[diesel_test_helper::test]
    fn serializing_named_composite_types() {
        #[derive(SqlType, QueryId, Debug, Clone, Copy)]
        #[diesel(postgres_type(name = "my_type"))]
        struct MyType;

        #[derive(Debug, AsExpression)]
        #[diesel(sql_type = MyType)]
        struct MyStruct<'a>(i32, &'a str);

        impl ToSql<MyType, Pg> for MyStruct<'_> {
            fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Pg>) -> serialize::Result {
                WriteTuple::<(Integer, Text)>::write_tuple(&(self.0, self.1), out)
            }
        }

        let conn = &mut pg_connection();

        crate::sql_query("CREATE TYPE my_type AS (i int4, t text)")
            .execute(conn)
            .unwrap();
        let sql = sql::<Bool>("(1, 'hi')::my_type = ").bind::<MyType, _>(MyStruct(1, "hi"));
        let res = crate::select(sql).get_result(conn);
        assert_eq!(Ok(true), res);
    }

    #[diesel_test_helper::test]
    fn invalid_element_size_for_records() {
        // check invalid element sizes
        let mut value = Vec::<u8>::new();

        // num elements
        value.write_i32::<NetworkEndian>(1).unwrap();
        // oid of the first element
        value.write_i32::<NetworkEndian>(1).unwrap();
        // element size
        value.write_i32::<NetworkEndian>(6).unwrap();
        value.write_i32::<NetworkEndian>(4).unwrap();
        let value = PgValue::for_test(&value);

        let res = <(i32,) as FromSql<Record<(Integer,)>, Pg>>::from_sql(value);
        assert!(res.is_err());
        assert_eq!(
            format!("{}", res.unwrap_err()),
            "Invalid element byte count: Expected at least 6 bytes, but only 4 bytes were received",
        );

        // check for invalid number of elements
        let mut value = Vec::<u8>::new();

        // num elements
        value.write_i32::<NetworkEndian>(1).unwrap();
        let value = PgValue::for_test(&value);

        let res = <(i32,) as FromSql<Record<(Integer,)>, Pg>>::from_sql(value);
        assert!(res.is_err());
        assert_eq!(
            format!("{}", res.unwrap_err()),
            "failed to fill whole buffer",
        );

        // check for zero oids
        // check invalid element sizes
        let mut value = Vec::<u8>::new();

        // num elements
        value.write_i32::<NetworkEndian>(1).unwrap();
        // oid of the first element
        value.write_i32::<NetworkEndian>(0).unwrap();
        // size of the first element
        value.write_i32::<NetworkEndian>(4).unwrap();
        // the value of the first element
        value.write_i32::<NetworkEndian>(42).unwrap();
        let value = PgValue::for_test(&value);

        let res = <(i32,) as FromSql<Record<(Integer,)>, Pg>>::from_sql(value);
        assert!(res.is_err());
        assert_eq!(format!("{}", res.unwrap_err()), "Oid's aren't zero");
    }
}
