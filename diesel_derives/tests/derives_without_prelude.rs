#![allow(dead_code)]
// Regression test for https://github.com/diesel-rs/diesel/issues/5506:
// these derives must compile without `diesel::prelude::*` in scope.
diesel::table! {
    prelude_free_users (id) {
        id -> Integer,
        name -> Text,
    }
}

mod m {
    use super::prelude_free_users as users; // deliberately no `use diesel::prelude::*`

    #[derive(diesel::AsChangeset)]
    #[diesel(table_name = users)]
    pub struct UpdateName {
        #[diesel(serialize_as = String)]
        pub name: String,
    }

    #[derive(diesel::AsChangeset)]
    #[diesel(table_name = users)]
    pub struct UpdateNameOptional {
        #[diesel(serialize_as = String)]
        pub name: Option<String>,
    }

    #[derive(diesel::Selectable, diesel::Queryable)]
    #[diesel(table_name = users)]
    pub struct Inner {
        pub id: i32,
    }

    #[derive(diesel::QueryableByName)]
    #[diesel(table_name = users)]
    pub struct Outer {
        #[diesel(embed)]
        pub inner: Inner,
        pub name: String,
    }
}
