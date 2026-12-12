extern crate diesel;

use diesel::pg::table_functions::unnest;
use diesel::prelude::*;
use diesel::query_source::rows_from;
use diesel::sql_types::{Array, Integer};

diesel::view! { numbers { value -> Integer, } }
diesel::view! { other_numbers { value -> Integer, } }
diesel::allow_tables_to_appear_in_same_query!(numbers, other_numbers);

fn main() {
    let rows = rows_from((unnest::<numbers::view, Array<Integer>, _>(vec![1]),));
    let _ = rows.select(numbers::value); //~ ERROR: cannot select `numbers::columns::value`
    let rows = rows_from((unnest::<numbers::view, Array<Integer>, _>(vec![1]),));
    let _ = rows.order(numbers::value); //~ ERROR: type mismatch resolving
    let rows = rows_from((unnest::<numbers::view, Array<Integer>, _>(vec![1]),));
    let _ = unnest::<other_numbers::view, Array<Integer>, _>(vec![1])
        .inner_join(rows.on(numbers::value.eq(1))); //~ ERROR: type mismatch resolving
    let rows = rows_from((unnest::<numbers::view, Array<Integer>, _>(vec![1]),));
    let field = rows.member(other_numbers::value);
    let _ = rows.select(field); //~ ERROR: type mismatch resolving

    let (first, second) = diesel::alias!(numbers as first, numbers as second);
    let first_rows = rows_from((unnest::<numbers::view, Array<Integer>, _>(vec![1]),)).aliased(first);
    let field = first_rows.member(numbers::value);
    let second_rows = rows_from((unnest::<numbers::view, Array<Integer>, _>(vec![1]),)).aliased(second);
    let _ = second_rows.select(field); //~ ERROR: type mismatch resolving

    let rows = rows_from((
        unnest::<numbers::view, Array<Integer>, _>(vec![1]),
        unnest::<numbers::view, Array<Integer>, _>(vec![2]),
    ));
    let field = rows.member(numbers::value);
    let _ = rows.select(field); //~ ERROR: the trait bound
}

fn plain_member_filter(connection: &mut PgConnection) {
    let rows = rows_from((unnest::<numbers::view, Array<Integer>, _>(vec![1]),));
    let field = rows.member(numbers::value);
    let _ = rows.filter(numbers::value.eq(1)).select(field).load::<Option<i32>>(connection); //~ ERROR: type mismatch resolving
}

fn call_and_rows_from_share_a_name(connection: &mut PgConnection) {
    let rows = rows_from((unnest::<numbers::view, Array<Integer>, _>(vec![1]),));
    let _ = unnest::<numbers::view, Array<Integer>, _>(vec![2])
        .inner_join(rows.on(true.into_sql::<diesel::sql_types::Bool>())) //~ ERROR: type mismatch resolving
        .select(diesel::dsl::count_star()) //~ ERROR: no method named `select`
        .load::<i64>(connection);
}

fn member_of_plain_call() {
    let rows = rows_from((unnest::<numbers::view, Array<Integer>, _>(vec![1]),));
    let field = rows.member(numbers::value);
    let _ = unnest::<numbers::view, Array<Integer>, _>(vec![2]).select(field);
    //~^ ERROR: TableFunctionColumnCount
    //~| ERROR: AppearsInFromClause
}
