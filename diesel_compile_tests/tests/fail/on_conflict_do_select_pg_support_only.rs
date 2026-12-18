extern crate diesel;

use diesel::*;

table! {
    users {
        id -> Integer,
        name -> VarChar,
    }
}

fn main() {
    use self::users::dsl::*;

    // sanity check: this compiles on PostgreSQL
    let mut connection = PgConnection::establish("").unwrap();
    insert_into(users)
        .values((id.eq(42), name.eq("John")))
        .on_conflict(id)
        .do_select()
        .get_result::<(i32, String)>(&mut connection)
        .unwrap();

    let mut connection = SqliteConnection::establish("").unwrap();
    insert_into(users)
        .values((id.eq(42), name.eq("John")))
        .on_conflict(id)
        .do_select()
        .execute(&mut connection);
    //~^ ERROR: `DoSelect<table>` is no valid SQL fragment for the `Sqlite` backend

    let mut connection = MysqlConnection::establish("").unwrap();
    insert_into(users)
        .values((id.eq(42), name.eq("John")))
        .on_conflict(dsl::DuplicatedKeys)
        .do_select()
        .execute(&mut connection);
    //~^ ERROR: `OnConflictValues<ValuesClause<_, table>, _, _>` is no valid SQL fragment for the `Mysql` backend

    let mut connection = MariadbConnection::establish("").unwrap();
    insert_into(users)
        .values((id.eq(42), name.eq("John")))
        .on_conflict(dsl::DuplicatedKeys)
        .do_select()
        .execute(&mut connection);
    //~^ ERROR: `OnConflictValues<ValuesClause<_, table>, _, _>` is no valid SQL fragment for the `Mariadb` backend
}
