use crate::schema::connection;
use diesel::connection::SimpleConnection;
use diesel::dsl::sql;
use diesel::pg::Pg;
use diesel::pg::table_functions::*;
use diesel::prelude::*;
use diesel::sql_types::*;
use std::ops::Bound;

#[derive(diesel::sql_types::SqlType)]
#[diesel(postgres_type(name = "Mood\"Type", schema = "pg_temp"))]
pub struct Mood;

#[derive(diesel::sql_types::SqlType)]
#[diesel(postgres_type(oid = 23, array_oid = 1007, name = "int4"))]
pub struct NamedInteger;

diesel::view! { records { number -> Integer, label -> Nullable<Text>, } }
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
