extern crate diesel;

use diesel::pg::table_functions::generate_series;
use diesel::prelude::*;
use diesel::sql_types::Bool;

diesel::view! { numbers { value -> Integer, } }
diesel::view! { other_numbers { value -> Integer, } }
diesel::allow_tables_to_appear_in_same_query!(numbers, other_numbers);

fn main() {
    let ordinal = generate_series::<numbers::view, _, _, _>(1, 2)
        .ordinality();
    let _ = generate_series::<numbers::view, _, _, _>(1, 2).select(ordinal); //~ ERROR: cannot select `Ordinality<numbers::view>`
    let _ = generate_series::<numbers::view, _, _, _>(1, 2).order(ordinal); //~ ERROR: type mismatch resolving
    let _ = generate_series::<other_numbers::view, _, _, _>(1, 2)
        .inner_join(generate_series::<numbers::view, _, _, _>(1, 2).on(ordinal.eq(1))); //~ ERROR: type mismatch resolving

    let right = generate_series::<numbers::view, _, _, _>(1, other_numbers::value)
        .with_ordinality();
    let ordinal = right.ordinality();
    let _ = generate_series::<other_numbers::view, _, _, _>(0, 1)
        .left_join_lateral(right.on(true.into_sql::<Bool>()))
        .select(ordinal);
        //~^ ERROR: type mismatch resolving
        //~| ERROR: cannot select `Ordinality<numbers::view>`
}

fn filter_without_ordinality(connection: &mut PgConnection) {
    let call = generate_series::<numbers::view, _, _, _>(1, 2);
    let ordinal = call.ordinality();
    let _ = call.filter(ordinal.eq(1)).select(numbers::value).load::<i32>(connection); //~ ERROR: type mismatch resolving
}
