extern crate diesel;

use diesel::prelude::*;

diesel::view! {
    open_items {
        id -> Integer,
        customer -> Text,
        amount -> Integer,
    }
}

fn main() {
    let conn = &mut SqliteConnection::establish(":memory:").unwrap();

    let _ = open_items::view
        .group_by(open_items::id)
        .select((open_items::id, open_items::amount))
        //~^ ERROR: type mismatch resolving `<id as IsContainedInGroupBy<amount>>::Output == Yes`
        .order(open_items::id)
        .load::<(i32, i32)>(conn);
}
