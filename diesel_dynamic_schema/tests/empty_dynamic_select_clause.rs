use diesel::prelude::*;
use diesel::result::{EmptyQuery, Error};
use diesel::sql_query;
use diesel::sql_types::Text;
use diesel_dynamic_schema::DynamicSelectClause;

use crate::{create_user_table, establish_connection, Backend};

fn assert_empty_query_err<T: core::fmt::Debug>(res: QueryResult<T>) {
    match res {
        Err(Error::QueryBuilderError(err)) if err.is::<EmptyQuery>() => {}
        other => panic!("expected EmptyQuery QueryBuilderError, got {:?}", other),
    }
}

#[test]
fn empty_select_clause() {
    let conn = &mut establish_connection();
    create_user_table(conn);
    sql_query("INSERT INTO users (name) VALUES ('ada'), ('bob')")
        .execute(conn)
        .unwrap();

    let users = diesel_dynamic_schema::table("users");
    let select = DynamicSelectClause::<Backend, _>::new();
    let res = users.select(select).execute(conn);
    assert_empty_query_err(res);
}

#[test]
fn empty_select_clause_boxed() {
    let conn = &mut establish_connection();
    create_user_table(conn);

    let users = diesel_dynamic_schema::table("users");
    let select = DynamicSelectClause::<Backend, _>::new();
    let res = users.select(select).into_boxed::<Backend>().execute(conn);
    assert_empty_query_err(res);
}

#[test]
fn empty_order_clause() {
    let conn = &mut establish_connection();
    create_user_table(conn);
    sql_query("INSERT INTO users (name) VALUES ('ada'), ('bob')")
        .execute(conn)
        .unwrap();

    let users = diesel_dynamic_schema::table("users");
    let name = users.column::<Text, _>("name");
    let order = DynamicSelectClause::<Backend, _>::new();
    let query = users.select(name).order_by(order);
    let sql = diesel::debug_query::<Backend, _>(&query).to_string();
    assert!(!sql.contains("ORDER BY"), "unexpected ORDER BY in: {}", sql);

    let rows = query.load::<String>(conn).unwrap();
    assert_eq!(rows.len(), 2);
}

#[test]
fn empty_order_clause_boxed() {
    let conn = &mut establish_connection();
    create_user_table(conn);
    sql_query("INSERT INTO users (name) VALUES ('ada'), ('bob')")
        .execute(conn)
        .unwrap();

    let users = diesel_dynamic_schema::table("users");
    let name = users.column::<Text, _>("name");
    let order = DynamicSelectClause::<Backend, _>::new();
    let query = users.select(name).into_boxed::<Backend>().order(order);
    let sql = diesel::debug_query::<Backend, _>(&query).to_string();
    assert!(!sql.contains("ORDER BY"), "unexpected ORDER BY in: {}", sql);

    let rows = query.load::<String>(conn).unwrap();
    assert_eq!(rows.len(), 2);
}

#[test]
fn empty_order_clause_with_then_order_by() {
    let conn = &mut establish_connection();
    create_user_table(conn);
    sql_query("INSERT INTO users (name) VALUES ('bob'), ('ada')")
        .execute(conn)
        .unwrap();

    let users = diesel_dynamic_schema::table("users");
    let name = users.column::<Text, _>("name");

    let empty_first = DynamicSelectClause::<Backend, _>::new();
    let rows = users
        .select(name)
        .order_by(empty_first)
        .then_order_by(name)
        .load::<String>(conn)
        .unwrap();
    assert_eq!(rows, vec!["ada".to_string(), "bob".to_string()]);

    let empty_second = DynamicSelectClause::<Backend, _>::new();
    let rows = users
        .select(name)
        .into_boxed::<Backend>()
        .order(empty_second)
        .then_order_by(name)
        .load::<String>(conn)
        .unwrap();
    assert_eq!(rows, vec!["ada".to_string(), "bob".to_string()]);

    let empty_trailing = DynamicSelectClause::<Backend, _>::new();
    let rows = users
        .select(name)
        .into_boxed::<Backend>()
        .order(name.desc())
        .then_order_by(empty_trailing)
        .load::<String>(conn)
        .unwrap();
    assert_eq!(rows, vec!["bob".to_string(), "ada".to_string()]);
}
