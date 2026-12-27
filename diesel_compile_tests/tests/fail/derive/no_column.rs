#[macro_use]
extern crate diesel;

table! {
    users {
        id -> Integer,
    }
}

#[derive(AsChangeset)]
//~^ ERROR: cannot find type `name` in module `users`
//~| ERROR: cannot find value `name` in module `users`
#[diesel(table_name = users)]
struct UserStruct1 {
    name: String,
}

#[derive(AsChangeset)]
//~^ ERROR: cannot find type `name` in module `users`
//~| ERROR: cannot find value `name` in module `users`
#[diesel(table_name = users)]
struct UserStruct2 {
    #[diesel(column_name = name)]
    full_name: String,
}

#[derive(AsChangeset)]
//~^ ERROR: cannot find type `name` in module `users`
//~| ERROR: cannot find value `name` in module `users`
#[diesel(table_name = users)]
struct UserTuple(#[diesel(column_name = name)] String);

fn main() {}
