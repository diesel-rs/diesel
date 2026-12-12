extern crate diesel;

use diesel::pg::table_functions::generate_series;
use diesel::prelude::*;
use diesel::query_source::rows_from;

diesel::view! { numbers { value -> Integer, } }

fn ungrouped_ordinality() {
    let call = generate_series::<numbers::view, _, _, _>(1, 2).with_ordinality();
    let ordinal = call.ordinality();
    let _ = call.group_by(numbers::value).select(ordinal); //~ ERROR: ValidGrouping
}

fn ungrouped_member() {
    let rows = rows_from((generate_series::<numbers::view, _, _, _>(1, 2),)).with_ordinality();
    let field = rows.member(numbers::value);
    let grouping = diesel::dsl::sql::<diesel::sql_types::Integer>("1 + 1");
    let _ = rows.group_by(grouping).select(field); //~ ERROR: ValidGrouping
}

fn main() {}
