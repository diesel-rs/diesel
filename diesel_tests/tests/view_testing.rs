use crate::schema::TestConnection;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::query_dsl::positional_order_dsl::PositionalOrderDsl;

diesel::view! {
    view {
        not_id -> Integer,
        name -> Text,
    }
}

diesel::view! {
    view2 {
        not_view_id -> Integer,
        title -> Text,
    }
}

diesel::view! {
    view_with_id {
        id -> Integer,
        amount -> Integer,
    }
}

diesel::allow_tables_to_appear_in_same_query!(view, view2);

fn view_test_setup() -> TestConnection {
    let mut conn = crate::schema::connection();
    #[cfg(not(any(feature = "mysql", feature = "mariadb")))]
    conn.batch_execute(
        "CREATE TEMPORARY VIEW view AS SELECT 42 AS not_id, 'John' AS name; \
          CREATE TEMPORARY VIEW view2 AS SELECT 42 AS not_view_id, 'views!!' AS title;",
    )
    .unwrap();

    #[cfg(any(feature = "mysql", feature = "mariadb"))]
    conn.batch_execute(
        "CREATE OR REPLACE VIEW view AS SELECT 42 AS not_id, 'John' AS name; \
          CREATE OR REPLACE VIEW view2 AS SELECT 42 AS not_view_id, 'views!!' AS title;",
    )
    .unwrap();

    conn
}

// todo: Write compile fail tests for cases that should not compile as for example:
//     - `view.find(42)` (No primary key)
//     - Insert
//     - Update
//     - Delete
//     - ? (Test what other methods to disallow)
// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn basic_query() {
    let conn = &mut view_test_setup();

    let res = view::view.load::<(i32, String)>(conn).unwrap();

    assert_eq!(res, [(42, "John".into())]);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn filter() {
    let conn = &mut view_test_setup();
    let res = view::view
        .filter(view::not_id.eq(42))
        .load::<(i32, String)>(conn)
        .unwrap();

    assert_eq!(res, [(42, "John".into())]);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn limit() {
    let conn = &mut view_test_setup();
    let res = view::view.limit(1).load::<(i32, String)>(conn).unwrap();

    assert_eq!(res, [(42, "John".into())]);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn limit_offset() {
    let conn = &mut view_test_setup();
    let res = view::view
        .limit(1)
        .offset(0)
        .load::<(i32, String)>(conn)
        .unwrap();

    assert_eq!(res, [(42, "John".into())]);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn order() {
    let conn = &mut view_test_setup();
    let res = view::view
        .order(view::name)
        .load::<(i32, String)>(conn)
        .unwrap();

    assert_eq!(res, [(42, "John".into())]);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn group_by() {
    let conn = &mut view_test_setup();
    let res = view::view
        .group_by((view::not_id, view::name))
        .load::<(i32, String)>(conn)
        .unwrap();

    assert_eq!(res, [(42, "John".into())]);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn inner_join() {
    let conn = &mut view_test_setup();
    let res = view::view
        .inner_join(view2::view.on(view::not_id.eq(view2::not_view_id)))
        .load::<((i32, String), (i32, String))>(conn)
        .unwrap();

    assert_eq!(res, [((42, "John".to_string()), (42, "views!!".into()))]);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn left_join() {
    let conn = &mut view_test_setup();
    let res = view::view
        .left_join(view2::view.on(view::not_id.eq(view2::not_view_id)))
        .load::<((i32, String), Option<(i32, String)>)>(conn)
        .unwrap();

    assert_eq!(
        res,
        [((42, "John".to_string()), Some((42, "views!!".into())))]
    );
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn distinct() {
    let conn = &mut view_test_setup();

    let res = view::view.distinct().load::<(i32, String)>(conn).unwrap();

    assert_eq!(res, [(42, "John".into())]);
}

#[test]
fn count() {
    let conn = &mut view_test_setup();

    let res = view::view.count().get_result::<i64>(conn).unwrap();

    assert_eq!(res, 1);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn first() {
    let conn = &mut view_test_setup();

    let res = view::view.first::<(i32, String)>(conn).unwrap();

    assert_eq!(res, (42, "John".into()));
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn alias() {
    let conn = &mut view_test_setup();
    let view_alias = diesel::alias!(view as view1);

    let name = view_alias
        .select(view_alias.field(view::name))
        .first::<String>(conn)
        .unwrap();
    assert_eq!(name, "John");
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn nullable_selection_through_a_join() {
    let conn = &mut view_test_setup();
    let res = view::view
        .left_join(view2::view.on(view::not_id.eq(view2::not_view_id)))
        .select((view::name, view2::title.nullable()))
        .load::<(String, Option<String>)>(conn)
        .unwrap();

    assert_eq!(res, [("John".to_string(), Some("views!!".into()))]);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn union() {
    let conn = &mut view_test_setup();
    let res = view::view
        .union(view2::view)
        .positional_order_by(2) // name is the second column
        .load::<(i32, String)>(conn)
        .unwrap();

    assert_eq!(res, [(42, "John".into()), (42, "views!!".into())]);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn union_through_an_alias() {
    let conn = &mut view_test_setup();
    let view_alias = diesel::alias!(view as view1);
    let res = view_alias
        .union(view2::view)
        .positional_order_by(2) // name is the second column
        .load::<(i32, String)>(conn)
        .unwrap();

    assert_eq!(res, [(42, "John".into()), (42, "views!!".into())]);
}

// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[test]
fn group_by_id_on_view() {
    let conn = &mut crate::schema::connection();
    #[cfg(not(any(feature = "mysql", feature = "mariadb")))]
    conn.batch_execute(
        "CREATE TEMPORARY VIEW view_with_id AS SELECT 1 AS id, 10 AS amount UNION ALL SELECT 1 AS id, 20 AS amount;",
    )
    .unwrap();
    #[cfg(any(feature = "mysql", feature = "mariadb"))]
    conn.batch_execute(
        "CREATE OR REPLACE VIEW view_with_id AS SELECT 1 AS id, 10 AS amount UNION ALL SELECT 1 AS id, 20 AS amount;",
    )
    .unwrap();

    let grouped_ids = view_with_id::view
        .group_by(view_with_id::id)
        .select(view_with_id::id)
        .load::<i32>(conn)
        .unwrap();
    assert_eq!(grouped_ids, [1]);

    let summed = view_with_id::view
        .group_by(view_with_id::id)
        .select((view_with_id::id, diesel::dsl::sum(view_with_id::amount)))
        .load::<(i32, Option<i64>)>(conn)
        .unwrap();
    assert_eq!(summed, [(1, Some(30))]);
}

// todo: test larger parts of `QueryDsl`
// todo: lock dsl
// todo: having
// todo: double check what else is missing
