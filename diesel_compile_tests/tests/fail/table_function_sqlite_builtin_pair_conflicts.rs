extern crate diesel;

use diesel::sqlite::table_functions::pragma_table_info;

diesel::table! {
    users (id) {
        id -> Integer,
    }
}

diesel::allow_tables_to_appear_in_same_query!(users, pragma_table_info);
//~^ ERROR: conflicting implementations of trait
//~| ERROR: conflicting implementations of trait

fn main() {}
