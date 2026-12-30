extern crate diesel;

use diesel::dsl::{count, max};
use diesel::*;

table! {
    users {
        id -> Integer,
    }
}

table! {
    posts {
        id -> Integer,
        user_id -> Integer,
    }
}

allow_tables_to_appear_in_same_query!(users, posts);

fn main() {
    use self::users::dsl::*;

    let _valid = users.select(max(id));
    let _valid = users.group_by(id).select((id, count(id)));
    let _valid = users.select(count(id).aggregate_filter(id.gt(0)));
    let _valid = users.select(count(id).aggregate_order(id));
    let _valid = self::users::table.inner_join(posts::table.on(self::users::id.eq(posts::user_id)));
    let _valid_window = users.select(max(count(id)).over());

    let source = users.select(max(count(id)));
    //~^ ERROR: mixing aggregate and not aggregate expressions is not allowed in SQL

    let source = users.group_by(count(id));
    //~^ ERROR: mixing aggregate and not aggregate expressions is not allowed in SQL

    let source = users.select(count(id).aggregate_filter(count(id).gt(1)));
    //~^ ERROR: mixing aggregate and not aggregate expressions is not allowed in SQL

    let source = users.select(count(id).aggregate_order(count(id)));
    //~^ ERROR: mixing aggregate and not aggregate expressions is not allowed in SQL

    let source = self::users::table.inner_join(posts::table.on(count(self::users::id).gt(0)));
    //~^ ERROR: mixing aggregate and not aggregate expressions is not allowed in SQL
}
