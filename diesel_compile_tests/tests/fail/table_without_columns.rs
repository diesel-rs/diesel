diesel::table! {
    table_without_columns {}
    //~^ ERROR: a table must have at least one column
}

diesel::view! {
    view_without_columns {}
    //~^ ERROR: a view must have at least one column
}

fn main() {}
