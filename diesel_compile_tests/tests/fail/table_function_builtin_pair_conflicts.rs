extern crate diesel;

use diesel::pg::table_functions::json_each;

diesel::table! {
    users {
        id -> Integer,
    }
}

diesel::allow_tables_to_appear_in_same_query!(users, json_each);
//~^ ERROR: conflicting implementations of trait
//~| ERROR: conflicting implementations of trait

fn main() {}
