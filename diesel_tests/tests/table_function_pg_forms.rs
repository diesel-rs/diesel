use crate::schema::connection;
use diesel::connection::SimpleConnection;
use diesel::dsl::sql;
use diesel::pg::Pg;
use diesel::pg::table_functions::*;
use diesel::prelude::*;
use diesel::query_source::rows_from;
use diesel::sql_types::*;
use std::ops::Bound;

#[derive(diesel::sql_types::SqlType)]
#[diesel(postgres_type(name = "Mood\"Type", schema = "pg_temp"))]
pub struct Mood;

#[derive(diesel::sql_types::SqlType)]
#[diesel(postgres_type(oid = 23, array_oid = 1007, name = "int4"))]
pub struct NamedInteger;

diesel::view! { records { number -> Integer, label -> Nullable<Text>, } }
diesel::view! { numbers { value -> Integer, } }
diesel::view! { other_numbers { value -> Integer, } }
diesel::view! {
    use diesel::sql_types::*;
    use super::{Mood, NamedInteger};
    typed_records {
        numbers -> Array<Nullable<Integer>>,
        optional -> Nullable<Integer>,
        span -> Range<Integer>,
        character -> CChar,
        mood -> Mood,
        named -> NamedInteger,
    }
}
diesel::view! {
    long_names {
        #[sql_name = "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyza"]
        value -> Integer,
    }
}
diesel::view! {
    max_names {
        #[sql_name = "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyza"]
        value -> Integer,
    }
}
diesel::allow_tables_to_appear_in_same_query!(records, numbers, other_numbers);

#[diesel_test_helper::test]
fn record_functions_load_all_four_forms() {
    let connection = &mut connection();
    let expected = vec![(7, Some("seven".to_owned()))];
    assert_eq!(
        json_to_record::<records::view, _, _>(sql::<Json>(
            "'{\"number\":7,\"label\":\"seven\"}'::json"
        ))
        .load::<(i32, Option<String>)>(connection)
        .unwrap(),
        expected
    );
    assert_eq!(
        jsonb_to_record::<records::view, _, _>(sql::<Jsonb>(
            "'{\"number\":7,\"label\":\"seven\"}'::jsonb"
        ))
        .load::<(i32, Option<String>)>(connection)
        .unwrap(),
        expected
    );
    assert_eq!(
        json_to_recordset::<records::view, _, _>(sql::<Json>(
            "'[{\"number\":7,\"label\":\"seven\"}]'::json"
        ))
        .load::<(i32, Option<String>)>(connection)
        .unwrap(),
        expected
    );
    let query = jsonb_to_recordset::<records::view, _, _>(sql::<Jsonb>(
        "'[{\"number\":7,\"label\":\"seven\"}]'::jsonb",
    ))
    .select((records::number, records::label));
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    assert!(
        rendered.contains("AS \"records\"(\"number\" \"int4\", \"label\" \"text\")"),
        "{rendered}"
    );
    assert_eq!(
        query.load::<(i32, Option<String>)>(connection).unwrap(),
        expected
    );
}

#[diesel_test_helper::test]
fn record_definitions_preserve_postgres_type_names() {
    let connection = &mut connection();
    connection
        .batch_execute("CREATE TYPE pg_temp.\"Mood\"\"Type\" AS ENUM ('happy')")
        .unwrap();
    let query = jsonb_to_recordset::<typed_records::view, _, _>(sql::<Jsonb>(r#"'[{"numbers":[1,null,3],"optional":null,"span":"[2,5)","character":"Q","mood":"happy","named":8}]'::jsonb"#))
        .select((typed_records::numbers, typed_records::optional, typed_records::span, typed_records::character, typed_records::mood.eq(sql::<Mood>("'happy'::pg_temp.\"Mood\"\"Type\"")), typed_records::named.eq(sql::<NamedInteger>("8"))));
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    for definition in [
        "\"numbers\" \"int4\"[]",
        "\"optional\" \"int4\"",
        "\"span\" \"int4range\"",
        "\"character\" \"char\"",
        "\"mood\" \"pg_temp\".\"Mood\"\"Type\"",
        "\"named\" \"int4\"",
    ] {
        assert!(rendered.contains(definition), "{rendered}");
    }
    let actual = query
        .load::<(
            Vec<Option<i32>>,
            Option<i32>,
            (Bound<i32>, Bound<i32>),
            u8,
            bool,
            bool,
        )>(connection)
        .unwrap();
    assert_eq!(
        actual,
        [(
            vec![Some(1), None, Some(3)],
            None,
            (Bound::Included(2), Bound::Excluded(5)),
            b'Q',
            true,
            true
        )]
    );
}

#[diesel_test_helper::test]
fn plain_and_aliased_calls_expose_ordinality() {
    let connection = &mut connection();
    let call = generate_series::<numbers::view, _, _, _>(4, 5).with_ordinality();
    let ordinal = call.ordinality();
    let query = call.select((numbers::value, ordinal)).order(ordinal);
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    assert!(
        rendered.contains("WITH ORDINALITY AS \"numbers\""),
        "{rendered}"
    );
    assert_eq!(
        query.load::<(i32, i64)>(connection).unwrap(),
        [(4, 1), (5, 2)]
    );
    let alias = diesel::alias!(numbers as renamed);
    let call = generate_series::<numbers::view, _, _, _>(4, 5)
        .with_ordinality()
        .aliased(alias);
    let ordinal = call.ordinality();
    let query = call
        .select((alias.field(numbers::value), ordinal))
        .order(ordinal);
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    assert!(
        rendered.contains("\"renamed\".\"ordinality\""),
        "{rendered}"
    );
    assert!(
        rendered.contains("WITH ORDINALITY AS \"renamed\""),
        "{rendered}"
    );
    assert_eq!(
        query.load::<(i32, i64)>(connection).unwrap(),
        [(4, 1), (5, 2)]
    );
}

#[diesel_test_helper::test]
fn lateral_calls_keep_both_ordinalities() {
    let connection = &mut connection();
    let (first, second) = diesel::alias!(numbers as first, numbers as second);
    let left = generate_series::<numbers::view, _, _, _>(1, 2)
        .aliased(first)
        .with_ordinality();
    let left_ordinal = left.ordinality();
    let right = generate_series::<numbers::view, _, _, _>(1, first.field(numbers::value))
        .aliased(second)
        .with_ordinality();
    let right_ordinal = right.ordinality();
    let query = left
        .inner_join_lateral(right.on(true.into_sql::<Bool>()))
        .select((
            first.field(numbers::value),
            left_ordinal,
            second.field(numbers::value),
            right_ordinal,
        ))
        .order((left_ordinal, right_ordinal));
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    assert_eq!(rendered.matches("WITH ORDINALITY").count(), 2);
    assert!(rendered.contains("\"first\".\"ordinality\""), "{rendered}");
    assert!(rendered.contains("\"second\".\"ordinality\""), "{rendered}");
    assert_eq!(
        query.load::<(i32, i64, i32, i64)>(connection).unwrap(),
        [(1, 1, 1, 1), (2, 2, 1, 1), (2, 2, 2, 2)]
    );
}

#[diesel_test_helper::test]
fn left_joined_ordinality_is_nullable() {
    let connection = &mut connection();
    let right =
        generate_series::<other_numbers::view, _, _, _>(1, numbers::value).with_ordinality();
    let ordinal = right.ordinality();
    let query = generate_series::<numbers::view, _, _, _>(0, 1)
        .left_join_lateral(right.on(true.into_sql::<Bool>()))
        .select((numbers::value, ordinal.nullable()))
        .order(numbers::value);
    assert_eq!(
        query.load::<(i32, Option<i64>)>(connection).unwrap(),
        [(0, None), (1, Some(1))]
    );
}

#[diesel_test_helper::test]
fn record_ordinality_uses_rows_from() {
    let connection = &mut connection();
    let call = jsonb_to_recordset::<records::view, _, _>(sql::<Jsonb>(
        r#"'[{"number":7},{"number":9}]'::jsonb"#,
    ))
    .with_ordinality();
    let ordinal = call.ordinality();
    let query = call.select((records::number, ordinal)).order(ordinal);
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    assert!(
        rendered.contains("ROWS FROM (jsonb_to_recordset("),
        "{rendered}"
    );
    assert!(
        rendered.contains(
            "AS (\"number\" \"int4\", \"label\" \"text\")) WITH ORDINALITY AS \"records\""
        ),
        "{rendered}"
    );
    assert_eq!(
        query.load::<(i32, i64)>(connection).unwrap(),
        [(7, 1), (9, 2)]
    );
}

#[diesel_test_helper::test]
fn rows_from_pads_record_and_base_members() {
    let connection = &mut connection();
    let rows = rows_from((
        unnest::<numbers::view, Array<Integer>, _>(vec![10, 20]),
        jsonb_to_recordset::<records::view, _, _>(sql::<Jsonb>(r#"'[{"number":7}]'::jsonb"#)),
    ));
    let selection = (
        rows.member(numbers::value),
        rows.member(records::number),
        rows.member(records::label),
    );
    let query = rows.select(selection).order(selection.0);
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    assert!(
        rendered.contains("ROWS FROM (unnest($1), jsonb_to_recordset("),
        "{rendered}"
    );
    assert!(
        rendered
            .contains("AS \"numbers\"(\"numbers.value\", \"records.number\", \"records.label\")"),
        "{rendered}"
    );
    assert_eq!(
        query
            .load::<(Option<i32>, Option<i32>, Option<String>)>(connection)
            .unwrap(),
        [(Some(10), Some(7), None), (Some(20), None, None)]
    );

    let rows = rows_from((
        unnest::<numbers::view, Array<Integer>, _>(vec![10]),
        jsonb_to_recordset::<records::view, _, _>(sql::<Jsonb>(
            r#"'[{"number":7},{"number":8}]'::jsonb"#,
        )),
    ))
    .with_ordinality();
    let ordinal = rows.ordinality();
    let selection = (
        rows.member(numbers::value),
        rows.member(records::number),
        ordinal,
    );
    let query = rows.select(selection).order(ordinal);
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    assert!(
        rendered.contains("WITH ORDINALITY AS \"numbers\""),
        "{rendered}"
    );
    assert_eq!(
        query
            .load::<(Option<i32>, Option<i32>, i64)>(connection)
            .unwrap(),
        [(Some(10), Some(7), 1), (None, Some(8), 2)]
    );
}

#[diesel_test_helper::test]
fn rows_from_items_join_other_items() {
    let connection = &mut connection();
    let rows = rows_from((generate_series::<numbers::view, _, _, _>(1, 2),)).with_ordinality();
    let member = rows.member(numbers::value);
    let ordinal = rows.ordinality();
    let query = generate_series::<other_numbers::view, _, _, _>(1, 3)
        .inner_join(rows.on(member.eq(other_numbers::value.nullable())))
        .select((other_numbers::value, member, ordinal))
        .order(other_numbers::value);
    assert_eq!(
        query.load::<(i32, Option<i32>, i64)>(connection).unwrap(),
        [(1, Some(1), 1), (2, Some(2), 2)]
    );
    let query = generate_series::<other_numbers::view, _, _, _>(1, 3)
        .left_join(rows.on(member.eq(other_numbers::value.nullable())))
        .select((other_numbers::value, member, ordinal.nullable()))
        .order(other_numbers::value);
    assert_eq!(
        query
            .load::<(i32, Option<i32>, Option<i64>)>(connection)
            .unwrap(),
        [
            (1, Some(1), Some(1)),
            (2, Some(2), Some(2)),
            (3, None, None)
        ]
    );
}

#[diesel_test_helper::test]
fn aliased_rows_from_preserves_member_names() {
    let connection = &mut connection();
    let alias = diesel::alias!(numbers as zipped);
    let rows = rows_from((
        unnest::<numbers::view, Array<Integer>, _>(vec![10]),
        jsonb_to_recordset::<records::view, _, _>(sql::<Jsonb>(r#"'[{"number":7}]'::jsonb"#)),
    ))
    .aliased(alias)
    .with_ordinality();
    let selection = (
        rows.member(numbers::value),
        rows.member(records::number),
        rows.ordinality(),
    );
    let query = rows.select(selection);
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    assert!(
        rendered.contains("\"zipped\".\"records.number\""),
        "{rendered}"
    );
    assert_eq!(
        query
            .load::<(Option<i32>, Option<i32>, i64)>(connection)
            .unwrap(),
        [(Some(10), Some(7), 1)]
    );
}

#[diesel_test_helper::test]
fn rows_from_rejects_names_longer_than_63_bytes() {
    let connection = &mut connection();
    let rows = rows_from((unnest::<max_names::view, Array<Integer>, _>(vec![1]),));
    let field = rows.member(max_names::value);
    assert_eq!(
        rows.select(field).load::<Option<i32>>(connection).unwrap(),
        [Some(1)]
    );
    let rows = rows_from((unnest::<long_names::view, Array<Integer>, _>(vec![1]),));
    let field = rows.member(long_names::value);
    let error = rows
        .select(field)
        .load::<Option<i32>>(connection)
        .unwrap_err();
    assert_matches!(error, diesel::result::Error::QueryBuilderError(_));
    assert!(
        error
            .to_string()
            .contains("abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyza"),
        "{error}"
    );
}

#[diesel_test_helper::test]
fn rows_from_supports_lateral_and_correlated_arguments() {
    let connection = &mut connection();
    let rows = rows_from((
        generate_series::<other_numbers::view, _, _, _>(1, numbers::value),
        jsonb_to_recordset::<records::view, _, _>(sql::<Jsonb>("'[]'::jsonb")),
    ))
    .with_ordinality();
    let field = rows.member(other_numbers::value);
    let ordinal = rows.ordinality();
    let query = generate_series::<numbers::view, _, _, _>(1, 2)
        .inner_join_lateral(rows.on(true.into_sql::<Bool>()))
        .select((numbers::value, field, ordinal))
        .order((numbers::value, ordinal));
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    assert!(
        rendered.contains("ROWS FROM (generate_series($3, \"numbers\".\"value\")"),
        "{rendered}"
    );
    assert_eq!(
        query.load::<(i32, Option<i32>, i64)>(connection).unwrap(),
        [(1, Some(1), 1), (2, Some(1), 1), (2, Some(2), 2)]
    );

    let rows = rows_from((generate_series::<other_numbers::view, _, _, _>(
        1,
        numbers::value,
    ),));
    let field = rows.member(other_numbers::value);
    let query = generate_series::<numbers::view, _, _, _>(0, 2)
        .filter(diesel::dsl::exists(rows.correlated().filter(field.eq(2))))
        .select(numbers::value);
    assert_eq!(query.load::<i32>(connection).unwrap(), [2]);
}

#[diesel_test_helper::test]
fn named_output_calls_expose_ordinality() {
    use diesel::pg::table_functions::jsonb_each_text;

    let connection = &mut connection();
    let call =
        jsonb_each_text::<Jsonb, _>(sql::<Jsonb>(r#"'{"key":"value"}'::jsonb"#)).with_ordinality();
    let ordinal = call.ordinality();
    let query = call.select((jsonb_each_text::key, jsonb_each_text::value, ordinal));
    let rendered = diesel::debug_query::<Pg, _>(&query).to_string();
    assert!(
        rendered.contains("WITH ORDINALITY AS \"jsonb_each_text\""),
        "{rendered}"
    );
    assert_eq!(
        query
            .load::<(String, Option<String>, i64)>(connection)
            .unwrap(),
        [("key".to_owned(), Some("value".to_owned()), 1)],
    );
}

#[diesel_test_helper::test]
fn ordinality_reaches_through_a_nested_join() {
    let connection = &mut connection();
    let call = generate_series::<numbers::view, _, _, _>(4, 5).with_ordinality();
    let ordinal = call.ordinality();
    let nested = generate_series::<other_numbers::view, _, _, _>(1, 1).inner_join(
        jsonb_to_recordset::<records::view, _, _>(sql::<Jsonb>(
            r#"'[{"number":7,"label":null}]'::jsonb"#,
        ))
        .on(true.into_sql::<Bool>()),
    );
    let query = call
        .inner_join(nested.on(true.into_sql::<Bool>()))
        .select((
            numbers::value,
            ordinal,
            other_numbers::value,
            records::number,
        ))
        .order(ordinal);
    assert_eq!(
        query.load::<(i32, i64, i32, i32)>(connection).unwrap(),
        [(4, 1, 1, 7), (5, 2, 1, 7)]
    );
}

#[diesel_test_helper::test]
fn ordinality_filters_an_exists_subselect() {
    diesel::view! { positions { value -> BigInt, } }
    diesel::allow_tables_to_appear_in_same_query!(numbers, positions);

    let connection = &mut connection();
    let call = generate_series::<numbers::view, _, _, _>(4, 6).with_ordinality();
    let ordinal = call.ordinality();
    let positions = generate_series::<positions::view, _, _, _>(2_i64, 3_i64)
        .filter(positions::value.eq(ordinal));
    let query = call
        .filter(diesel::dsl::exists(positions))
        .select((numbers::value, ordinal))
        .order(ordinal);
    assert_eq!(
        query.load::<(i32, i64)>(connection).unwrap(),
        [(5, 2), (6, 3)]
    );
}

#[diesel_test_helper::test]
fn correlated_calls_keep_their_ordinality() {
    let connection = &mut connection();
    let inner =
        generate_series::<other_numbers::view, _, _, _>(numbers::value, 5).with_ordinality();
    let inner_ordinal = inner.ordinality();
    let query = generate_series::<numbers::view, _, _, _>(4, 5)
        .select((
            numbers::value,
            inner
                .correlated()
                .filter(other_numbers::value.eq(5))
                .select(inner_ordinal)
                .single_value(),
        ))
        .order(numbers::value);
    assert_eq!(
        query.load::<(i32, Option<i64>)>(connection).unwrap(),
        [(4, Some(2)), (5, Some(1))]
    );
}

#[diesel_test_helper::test]
fn function_fields_group_by_themselves() {
    let connection = &mut connection();
    let call = generate_series::<numbers::view, _, _, _>(1, 2).with_ordinality();
    let ordinal = call.ordinality();
    let query = call
        .group_by(ordinal)
        .select((ordinal, diesel::dsl::count_star()))
        .order(ordinal);
    assert_eq!(
        query.load::<(i64, i64)>(connection).unwrap(),
        [(1, 1), (2, 1)]
    );

    let rows = rows_from((generate_series::<numbers::view, _, _, _>(1, 2),));
    let field = rows.member(numbers::value);
    let query = rows
        .group_by(field)
        .select((field, diesel::dsl::count_star()))
        .order(field);
    assert_eq!(
        query.load::<(Option<i32>, i64)>(connection).unwrap(),
        [(Some(1), 1), (Some(2), 1)]
    );
}

#[diesel_test_helper::test]
fn record_functions_accept_nullable_lateral_documents() {
    diesel::view! { documents { document -> Nullable<Jsonb>, } }
    diesel::allow_tables_to_appear_in_same_query!(documents, records);

    let connection = &mut connection();
    let documents = jsonb_to_recordset::<documents::view, _, _>(sql::<Jsonb>(
        r#"'[{"document":[{"number":7}]},{"document":null}]'::jsonb"#,
    ));
    let query = documents
        .left_join_lateral(
            jsonb_to_recordset::<records::view, _, _>(documents::document)
                .on(true.into_sql::<Bool>()),
        )
        .select(records::number.nullable())
        .order(records::number.nullable());
    assert_eq!(
        query.load::<Option<i32>>(connection).unwrap(),
        [Some(7), None]
    );
}

#[diesel_test_helper::test]
fn rows_from_members_filter_a_subselect() {
    let connection = &mut connection();
    let rows = rows_from((generate_series::<numbers::view, _, _, _>(1, 2),));
    let field = rows.member(numbers::value);
    let query = generate_series::<other_numbers::view, _, _, _>(1, 2)
        .filter(diesel::dsl::exists(rows.filter(field.eq(1))))
        .select(other_numbers::value);
    assert_eq!(query.load::<i32>(connection).unwrap(), [1, 2]);
}
