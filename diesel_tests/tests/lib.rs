#![recursion_limit = "1024"]

#[macro_use]
extern crate assert_matches;

#[macro_use]
extern crate diesel;

fn format_error(error: &dyn std::error::Error) -> String {
    std::iter::successors(Some(error), |error| error.source())
        .map(|error| error.to_string())
        .collect::<Vec<_>>()
        .join(": ")
}

mod aggregate_expressions;
mod alias;
mod allow_tables_to_appear_in_same_query;
#[cfg(not(feature = "sqlite"))]
mod annotations;
mod associations;
mod boxed_clone_queries;
mod boxed_queries;
mod cast;
mod collation;
mod combination;
mod connection;
#[cfg(feature = "postgres")]
mod copy;
#[cfg(feature = "postgres")]
mod custom_types;
mod debug;
mod delete;
mod deserialization;
mod distinct;
mod errors;
mod expressions;
mod filter;
mod filter_operators;
mod find;
mod group_by;
mod has_query;
mod having;
mod index;
mod insert;
mod insert_from_select;
mod instrumentation;
mod internal_details;
mod joins;
mod limit_offset;
mod macros;
mod migrations;
#[cfg(feature = "postgres")]
mod only;
#[cfg(not(feature = "sqlite"))]
mod operations;
mod option_has_table;
mod order;
mod perf_details;
#[cfg(feature = "postgres")]
mod query_fragment;
mod raw_sql;
mod schema;
mod schema_dsl;
mod schema_inference;
mod select;
mod select_by;
mod serialize_as;
#[cfg(feature = "sqlite")]
mod sqlite_pragma;
#[cfg(feature = "sqlite")]
mod table_cfg_columns;
#[cfg(feature = "postgres")]
mod table_function_pg_builtins;
#[cfg(feature = "postgres")]
mod table_function_pg_forms;
#[cfg(all(feature = "sqlite", not(miri)))]
mod table_function_sqlite_builtins;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod table_functions;
mod transactions;
mod types;
mod types_roundtrip;
mod update;
mod view_testing;
mod window_functions;
