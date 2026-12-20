extern crate diesel;

use diesel::pg::table_functions::generate_series;
use diesel::prelude::*;
use diesel::query_source::rows_from;

diesel::view! { big_numbers { value -> BigInt, } }

fn main() {
    let connection = &mut PgConnection::establish("").unwrap();
    let rows = rows_from((generate_series::<big_numbers::view, _, _, _>(
        1_i64,
        diesel::dsl::count_star(),
    ),));
    let field = rows.member(big_numbers::value);
    let _ = rows.select(field).load::<Option<i64>>(connection);
    //~^ ERROR: the trait bound
}
