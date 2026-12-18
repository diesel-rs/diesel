extern crate diesel;

use diesel::pg::table_functions::generate_series;
use diesel::prelude::*;

diesel::view! { numbers { value -> Integer, } }

fn ungrouped_ordinality() {
    let call = generate_series::<numbers::view, _, _, _>(1, 2).with_ordinality();
    let ordinal = call.ordinality();
    let _ = call.group_by(numbers::value).select(ordinal); //~ ERROR: ValidGrouping
}

fn main() {}
