extern crate diesel;

use diesel::pg::returning::old;
use diesel::prelude::*;
use diesel::*;

table! {
    users {
        id -> Integer,
        name -> VarChar,
    }
}

#[derive(Insertable)]
#[diesel(table_name = users)]
pub struct NewUser(#[diesel(column_name = name)] String);

fn main() {
    use self::users::dsl::*;

    let mut connection = PgConnection::establish("").unwrap();

    // INSERT ... ON CONFLICT DO SELECT: the existing row is returned,
    // so `old(col)` would add nothing.
    insert_into(users)
        .values(&NewUser("Hello".into()))
        .on_conflict(id)
        .do_select()
        .returning(old(name))
        //~^ ERROR: cannot select `diesel::pg::returning::old_impl::Old<columns::name>` from `ReturningQuerySource<_, table>`
        .get_result::<String>(&mut connection)
        //~^ ERROR: cannot select `diesel::pg::returning::old_impl::Old<columns::name>` from `ReturningQuerySource<_, table>`
        .unwrap();
}
