extern crate diesel;

use diesel::pg::Pg;
use diesel::prelude::*;
use diesel::sql_types::{Integer, Text};

view! { json_each { value -> Text, } }

#[declare_sql_function]
extern "SQL" {
    #[query_source(json_each, base_type)]
    fn json_values(json: Text) -> json_each::SqlType;
}

fn main() {
    let connection = &mut PgConnection::establish("").unwrap();
    json_values("[]")
        .filter(diesel::dsl::exists(
            diesel::dsl::rows_from((json_values(json_each::value),))
                .correlated()
                .select(1.into_sql::<Integer>())
                .into_boxed::<Pg>(),
        ))
        .load::<(String,)>(connection);
        //~^ ERROR: type mismatch resolving
}
