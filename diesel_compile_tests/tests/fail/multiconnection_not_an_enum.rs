extern crate diesel;

#[derive(diesel::MultiConnection)]
struct NotAnEnum(diesel::SqliteConnection);
//~^ ERROR: Only enums are supported as multiconnection type

fn main() {}
