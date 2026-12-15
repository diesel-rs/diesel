extern crate diesel;

use diesel::sqlite::{SqliteBindValue, SqliteTableFunctionRow, SqliteTableFunctionRows};

struct LocalSqlType;

impl SqliteTableFunctionRow<LocalSqlType> for (i32,) {
    //~^ ERROR: the trait bound `(i32,): ResultRow<LocalSqlType>` is not satisfied
    fn push_to(&self, rows: &mut SqliteTableFunctionRows) -> diesel::QueryResult<()> {
        rows.push([SqliteBindValue::from(self.0)])
    }
}

fn main() {}
