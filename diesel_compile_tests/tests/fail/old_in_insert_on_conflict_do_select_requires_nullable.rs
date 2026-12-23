extern crate diesel;

use diesel::pg::returning::old;
use diesel::prelude::*;
use diesel::*;

table! {
    users {
        id -> Integer,
        name -> Text,
    }
}

fn main() {
    let mut connection = PgConnection::establish("...").unwrap();

    insert_into(users::table)
        .values(users::name.eq(""))
        .on_conflict(users::id)
        .do_select()
        .returning(old(users::name))
        //~^ ERROR: cannot select `diesel::pg::returning::old_impl::Old<columns::name>` from `ReturningQuerySource<_, table>`
        .get_result::<String>(&mut connection)
        //~^ ERROR: cannot select `diesel::pg::returning::old_impl::Old<columns::name>` from `ReturningQuerySource<_, table>`
        .unwrap();

    insert_into(users::table)
        .values(users::name.eq(""))
        .on_conflict(users::id)
        .do_select()
        .returning(old(users::name).nullable())
        .get_result::<Option<String>>(&mut connection)
        .unwrap();
}
