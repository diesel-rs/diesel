extern crate diesel;

use diesel::prelude::*;
use diesel::{MariadbConnection, MysqlConnection};

table! {
    users (id) {
        id -> Integer,
    }
}

fn main() {
    let mysql_connection = &mut MysqlConnection::establish("").unwrap();
    users::table
        .drop_table()
        .cascade()
        .execute(mysql_connection);
    //~^ ERROR: `Mysql` does not support cascade semantics

    let mariadb_connection = &mut MariadbConnection::establish("").unwrap();
    users::table
        .drop_table()
        .cascade()
        .execute(mariadb_connection);
    //~^ ERROR: `Mariadb` does not support cascade semantics
}
