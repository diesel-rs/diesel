extern crate diesel;

use diesel::prelude::*;

table! {
     users {
         id -> Integer,
         name -> Text,
     }
}

fn main() {
    use self::users::dsl::*;
    // Sanity check that expression methods are in scope
    users.filter(id.is_not_null());
    users.filter(id.eq_any(users.select(id)));

    users.filter((id, name).is_not_null());
    //~^ ERROR: the method `is_not_null` exists for tuple `(columns::id, columns::name)`, but its trait bounds were not satisfied
    users.filter((id, name).eq_any(users.select((name, id))));
    //~^ ERROR: the trait bound `SelectStatement<_, _>: AsInExpression<_>` is not satisfied
    users.filter((id, name).eq_any(vec![("Sean", 1)]));
    //~^ ERROR: is not satisfied
}
