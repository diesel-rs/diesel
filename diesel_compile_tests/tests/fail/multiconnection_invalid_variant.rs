extern crate diesel;

#[derive(diesel::MultiConnection)]
enum InvalidVariant {
    Sqlite(diesel::SqliteConnection),
    Unit,
    //~^ ERROR: Only enums with one field per variant are supported
}

fn main() {}
