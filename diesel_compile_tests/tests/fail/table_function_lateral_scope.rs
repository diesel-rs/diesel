extern crate diesel;

use diesel::prelude::*;
use diesel::sql_types::Text;

table! { users { id -> Integer, name -> Text, } }
table! { posts { id -> Integer, title -> Text, } }
view! { json_each { value -> Text, } }
allow_tables_to_appear_in_same_query!(users, posts, json_each);

#[declare_sql_function]
extern "SQL" {
    #[query_source(json_each)]
    fn json_each(json: Text) -> json_each::SqlType;
    #[query_source(json_each, base_type)]
    fn json_values(json: Text) -> json_each::SqlType;
}

fn main() {
    users::table.inner_join_lateral(json_each(posts::title).on(json_each::value.eq(users::name)));
    //~^ ERROR: type mismatch resolving `<table as AppearsInFromClause<table>>::Count == Once`
}

fn argument_to_the_right() {

    users::table
        .inner_join_lateral(json_each(posts::title).on(json_each::value.eq(users::name)))
        //~^ ERROR: type mismatch resolving `<table as AppearsInFromClause<table>>::Count == Once`
        .inner_join(posts::table.on(posts::id.eq(users::id)));
}

fn argument_outside_parenthesized_join() {

    users::table.inner_join(
        posts::table
            .inner_join_lateral(json_each(users::name).on(json_each::value.eq(posts::title)))
            //~^ ERROR: type mismatch resolving `<table as AppearsInFromClause<table>>::Count == Once`
            .on(posts::id.eq(users::id)),
    );
}

fn correlated_argument_is_absent() {
    let connection = &mut SqliteConnection::establish(":memory:").unwrap();
    users::table
        .filter(diesel::dsl::exists(json_each(posts::title).correlated()))
        .load::<(i32, String)>(connection);
        //~^ ERROR: type mismatch resolving `<table as AppearsInFromClause<table>>::Count == Once`
}

fn rows_from_argument_not_on_the_left() {
    users::table.inner_join_lateral(
    //~^ ERROR: type mismatch resolving `<table as AppearsInFromClause<table>>::Count == Once`
        diesel::dsl::rows_from((json_values(posts::title),))
            .on(diesel::dsl::sql::<diesel::sql_types::Bool>("true")),
    );
}

fn rows_from_correlated_argument_is_absent() {
    let connection = &mut PgConnection::establish("").unwrap();
    users::table
        .filter(diesel::dsl::exists(
            diesel::dsl::rows_from((json_values(posts::title),)).correlated(),
        ))
        .load::<(i32, String)>(connection);
        //~^ ERROR: type mismatch resolving `<table as AppearsInFromClause<table>>::Count == Once`
}
