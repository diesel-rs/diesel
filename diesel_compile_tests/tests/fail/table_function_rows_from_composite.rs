extern crate diesel;

use diesel::query_source::rows_from;
use diesel::sql_types::Integer;

diesel::view! { records { number -> Integer, } }

#[diesel::declare_sql_function]
extern "SQL" {
    #[query_source(records)]
    fn composite_rows(number: Integer) -> records::SqlType;
}

fn main() {
    let _ = rows_from((composite_rows(1),)); //~ ERROR: the trait bound `NoColumnAliases: MemberMode` is not satisfied
}
